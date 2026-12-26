use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use auto_get_download::publish::ExpectedChecksum;
use auto_get_download::{download_file, DownloadEvent, DownloadMode, DownloadRequest, Source};
use flate2::read::DeflateDecoder;
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use super::index::{self, Artifact, BinaryPatch, PROVIDER};
use super::launcher_target::{app_executable, TARGET_FILE};
use super::layout::Layout;
use crate::contract::{
    Code, InstallError, Interface, Result, RollbackReceipt, SCHEMA_VERSION,
};
use crate::provider::InstallProgress;
use crate::store::{ProfileLock, LOCK_TIMEOUT};

pub const RECEIPT: &str = ".auto-install.json";
pub const APP_STATE: &str = ".auto-app-state.json";
const VERSIONS_DIR: &str = "versions";
const MAX_UNPACKED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_RANGE_GAP_BYTES: u64 = 4 * 1024;
const MAX_COALESCED_RANGE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct FileMap {
    schema: String,
    #[allow(dead_code)]
    zip_name: String,
    zip_bytes: u64,
    zip_sha256: String,
    entries: Vec<FileMapEntry>,
}

#[derive(Deserialize)]
struct FileMapEntry {
    path: String,
    data_offset: u64,
    compressed_size: u64,
    uncompressed_size: u64,
    method: u16,
    crc32: u32,
    sha256: String,
    #[serde(default)]
    unix_mode: Option<u32>,
}

struct IncrementalStats {
    filemap_bytes: u64,
    reused_files: usize,
    reused_bytes: u64,
    patched_files: usize,
    patched_bytes: u64,
    downloaded_files: usize,
    downloaded_bytes: u64,
}

#[derive(Deserialize)]
struct Manifest {
    app: String,
    version: String,
    source_revision: String,
    files: Vec<ManifestFile>,
}

#[derive(Deserialize)]
struct ManifestFile {
    path: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub title: String,
    pub version: String,
    pub index_url: String,
    pub archive_sha256: String,
    pub entrypoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppState {
    pub schema: u32,
    pub id: String,
    pub active_version: String,
    /// Relative directory inside `apps/<id>/`: "" for legacy flat layout, or "versions/<ver>".
    pub active_rel: String,
    /// Relative path to executable inside `apps/<id>/`.
    pub active_entrypoint: String,
    pub active_archive_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_rel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_entrypoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_archive_sha256: Option<String>,
}

fn replace_file_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| failure(format!("path has no parent: {}", path.display())))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| io_at(path, e))?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| io_at(path, e))?;
    temp.persist(path).map_err(|e| io_at(path, e.error))?;
    Ok(())
}

fn failure(message: impl Into<String>) -> InstallError {
    InstallError::new(Code::ProviderFailed, message)
}

fn io_at(path: &Path, e: io::Error) -> InstallError {
    failure(format!("{}: {e}", path.display()))
}

/// Copy and hash the very same byte stream, stopping at the declared limit.
fn copy_checked(
    mut input: impl Read,
    mut output: impl Write,
    limit: u64,
) -> io::Result<(u64, String)> {
    let mut buffer = [0; 64 * 1024];
    let mut hash = Context::new(&SHA256);
    let mut bytes = 0;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        if bytes > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "input exceeded the declared size",
            ));
        }
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
    }
    Ok((bytes, hex::encode(hash.finish())))
}

fn download_zip(
    profile: &Path,
    path: &Path,
    artifact: &Artifact,
    progress: &mut dyn FnMut(InstallProgress),
) -> Result<DownloadMode> {
    let total = artifact.bytes;
    if let Some(fixture_zip) = index::fixture_archive_path(profile, artifact)? {
        progress(InstallProgress::Connecting { total });
        let input = File::open(&fixture_zip).map_err(|e| io_at(&fixture_zip, e))?;
        let mut output = File::create_new(path).map_err(|e| io_at(path, e))?;
        let checked = copy_checked(input, &mut output, total);
        drop(output);
        let (bytes, sha256) = match checked {
            Ok(result) => result,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let _ = fs::remove_file(path);
                return Err(failure(
                    "downloaded ZIP does not match the signed length and SHA-256",
                ));
            }
            Err(e) => {
                let _ = fs::remove_file(path);
                return Err(io_at(path, e));
            }
        };
        progress(InstallProgress::Downloading { bytes, total });
        progress(InstallProgress::Verifying);
        if bytes != total || sha256 != artifact.sha256 {
            let _ = fs::remove_file(path);
            return Err(failure(
                "downloaded ZIP does not match the signed length and SHA-256",
            ));
        }
        return Ok(DownloadMode::Single);
    }
    let source = Source::parse(&artifact.url).map_err(failure)?;
    let checksum = ExpectedChecksum::parse("sha256", &artifact.sha256).map_err(failure)?;
    let request = DownloadRequest {
        source: &source,
        destination: path,
        bytes: total,
        checksum: &checksum,
    };
    progress(InstallProgress::Connecting { total });
    // Keep the synchronous caller and its progress callback on the same thread.
    // The transfer owns its Tokio runtime, including when invoked from a UI host.
    std::thread::scope(|scope| {
        let (send, events) = std::sync::mpsc::sync_channel(32);
        let worker = std::thread::Builder::new()
            .name("auto-pacs-download".into())
            .spawn_scoped(scope, move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| failure(error.to_string()))?;
                runtime.block_on(async {
                    let client = index::download_client()?;
                    download_file(&client, request, |event| {
                        let _ = send.send(event);
                    })
                    .await
                    .map_err(|error| match error.code {
                        "timeout" => InstallError::new(
                            Code::ProviderUnavailable,
                            "Download from github.com timed out",
                        ),
                        "transport" => InstallError::new(
                            Code::ProviderUnavailable,
                            "Could not complete the HTTPS download from github.com",
                        ),
                        "http_status" => InstallError::new(
                            Code::ProviderUnavailable,
                            format!("github.com {}", error.message),
                        ),
                        "length_mismatch" | "checksum_mismatch" | "truncated_response" => {
                            failure("downloaded ZIP does not match the signed length and SHA-256")
                        }
                        _ => failure(error.message),
                    })
                })
            })
            .map_err(|error| failure(error.to_string()))?;
        for event in events {
            match event {
                DownloadEvent::Downloading(bytes) => {
                    progress(InstallProgress::Downloading { bytes, total })
                }
                DownloadEvent::Verifying => progress(InstallProgress::Verifying),
            }
        }
        worker
            .join()
            .map_err(|_| failure("AutoGet download worker stopped unexpectedly"))?
    })
}

fn extract_zip(zip_path: &Path, staging: &Path, artifact: &Artifact) -> Result<()> {
    let file = File::open(zip_path).map_err(|e| io_at(zip_path, e))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| failure(format!("cannot read signed ZIP: {e}")))?;
    if zip.len() > 10_000 {
        return Err(failure("AutoPacs ZIP contains too many entries"));
    }

    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut unpacked = 0u64;
    for offset in 0..zip.len() {
        let entry = zip
            .by_index(offset)
            .map_err(|e| failure(format!("cannot read ZIP entry: {e}")))?;
        let is_dir = entry.is_dir();
        let raw = entry.name();
        let path = if is_dir {
            raw.trim_end_matches('/')
        } else {
            raw
        };
        let raw_mode = entry.unix_mode().unwrap_or(0);
        let mode = raw_mode & 0o170000;
        if !index::valid_path(path)
            || (path != "payload" && !path.starts_with("payload/"))
            || !(mode == 0 || is_dir && mode == 0o040000 || !is_dir && mode == 0o100000)
            || entry.enclosed_name().is_none()
            || !seen.insert(path.to_lowercase())
        {
            return Err(failure(format!("unsafe or duplicate ZIP path: {raw}")));
        }
        let output = staging.join(path);
        if is_dir {
            fs::create_dir_all(&output).map_err(|e| io_at(&output, e))?;
            continue;
        }
        if path == "payload"
            || [RECEIPT, TARGET_FILE, APP_STATE]
                .iter()
                .any(|name| path.eq_ignore_ascii_case(&format!("payload/{name}")))
        {
            return Err(failure(format!("reserved ZIP path: {raw}")));
        }
        let size = entry.size();
        unpacked = unpacked
            .checked_add(size)
            .filter(|total| *total <= MAX_UNPACKED_BYTES)
            .ok_or_else(|| failure("AutoPacs ZIP exceeds the expanded size limit"))?;
        let relative = path
            .strip_prefix("payload/")
            .expect("verified ZIP prefix")
            .to_owned();
        let parent = output.parent().expect("ZIP output has a parent");
        fs::create_dir_all(parent).map_err(|e| io_at(parent, e))?;
        let mut output_file = File::create_new(&output).map_err(|e| io_at(&output, e))?;
        let file = copy_checked(entry, &mut output_file, size).map_err(|e| io_at(&output, e))?;
        drop(output_file);
        if file.0 != size {
            return Err(failure(format!("truncated ZIP entry {relative}")));
        }
        #[cfg(unix)]
        if (raw_mode & 0o111) != 0 {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&output)
                .map_err(|e| io_at(&output, e))?
                .permissions();
            perms.set_mode(perms.mode() | 0o755);
            fs::set_permissions(&output, perms).map_err(|e| io_at(&output, e))?;
        }
        files.insert(relative, file);
    }

    verify_staged_manifest(staging, artifact, &mut files)
}

fn verify_staged_manifest(
    staging: &Path,
    artifact: &Artifact,
    files: &mut BTreeMap<String, (u64, String)>,
) -> Result<()> {
    let manifest_relative = artifact
        .manifest_path
        .strip_prefix("payload/")
        .expect("validated manifest path");
    let manifest_size = files
        .remove(manifest_relative)
        .ok_or_else(|| failure("signed release manifest is missing"))?
        .0;
    if manifest_size > MAX_MANIFEST_BYTES {
        return Err(failure("release manifest exceeds the size limit"));
    }
    let manifest_path = staging.join(&artifact.manifest_path);
    let manifest_bytes = fs::read(&manifest_path).map_err(|e| io_at(&manifest_path, e))?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| failure(format!("invalid release manifest: {e}")))?;
    if manifest.app != artifact.id
        || manifest.version != artifact.version
        || manifest.source_revision != artifact.source_commit
    {
        return Err(failure(
            "release manifest identity differs from the signed index",
        ));
    }
    let entrypoint = artifact
        .entrypoint
        .strip_prefix("payload/")
        .expect("validated entrypoint");
    if !files.contains_key(entrypoint) {
        return Err(failure("signed entrypoint is missing from the ZIP"));
    }
    for file in manifest.files {
        if !index::valid_path(&file.path)
            || files.remove(&file.path) != Some((file.bytes, file.sha256))
        {
            return Err(failure(format!(
                "release manifest checksum mismatch: {}",
                file.path
            )));
        }
    }
    if !files.is_empty() {
        return Err(failure(
            "ZIP contains files omitted from the release manifest",
        ));
    }
    Ok(())
}

fn fetch_filemap_bytes(profile: &Path, artifact: &Artifact) -> Result<Option<Vec<u8>>> {
    let Some(fm_url) = artifact.filemap_url.as_deref() else {
        return Ok(None);
    };
    let Some(expected_sha) = artifact.filemap_sha256.as_deref() else {
        return Ok(None);
    };
    let raw = if let Some(loopback_url) = index::fixture_range_url(profile, fm_url)? {
        let client = index::range_client(true)?;
        let resp = client
            .get(&loopback_url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(index::network)?;
        let mut buf = Vec::new();
        resp.take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| failure(format!("cannot read fixture filemap: {e}")))?;
        buf
    } else if let Some(fm_path) = index::fixture_filemap_path(profile, artifact)? {
        let file = File::open(&fm_path).map_err(|e| io_at(&fm_path, e))?;
        let mut buf = Vec::new();
        file.take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| io_at(&fm_path, e))?;
        buf
    } else {
        let client = index::range_client(false)?;
        let resp = client
            .get(fm_url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(index::network)?;
        let mut buf = Vec::new();
        resp.take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| failure(format!("cannot read remote filemap: {e}")))?;
        buf
    };
    if raw.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(failure("AutoPacs filemap exceeds size limit"));
    }
    let actual_sha = hex::encode(ring::digest::digest(&SHA256, &raw));
    if actual_sha != expected_sha {
        return Err(failure("AutoPacs filemap SHA-256 mismatch"));
    }
    Ok(Some(raw))
}

fn fetch_zip_range(
    profile: &Path,
    artifact: &Artifact,
    start: u64,
    len: u64,
) -> Result<Vec<u8>> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let end = start
        .checked_add(len)
        .and_then(|v| v.checked_sub(1))
        .filter(|e| *e < artifact.bytes)
        .ok_or_else(|| failure("filemap range out of bounds"))?;
    if let Some(loopback_url) = index::fixture_range_url(profile, &artifact.url)? {
        let client = index::range_client(true)?;
        let resp = client
            .get(&loopback_url)
            .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
            .send()
            .map_err(index::network)?;
        if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(failure(format!(
                "range server returned HTTP {} instead of 206",
                resp.status().as_u16()
            )));
        }
        let mut buf = Vec::with_capacity(len as usize);
        resp.take(len + 1)
            .read_to_end(&mut buf)
            .map_err(|e| failure(format!("range read failed: {e}")))?;
        if buf.len() as u64 != len {
            return Err(failure("range response length mismatch"));
        }
        return Ok(buf);
    }
    if let Some(fixture_zip) = index::fixture_archive_path(profile, artifact)? {
        let mut file = File::open(&fixture_zip).map_err(|e| io_at(&fixture_zip, e))?;
        file.seek(SeekFrom::Start(start))
            .map_err(|e| io_at(&fixture_zip, e))?;
        let mut buf = vec![0u8; len as usize];
        file.read_exact(&mut buf)
            .map_err(|e| io_at(&fixture_zip, e))?;
        return Ok(buf);
    }
    let client = index::range_client(false)?;
    let resp = client
        .get(&artifact.url)
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .send()
        .map_err(index::network)?;
    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(failure(format!(
            "remote server returned HTTP {} instead of 206",
            resp.status().as_u16()
        )));
    }
    let mut buf = Vec::with_capacity(len as usize);
    resp.take(len + 1)
        .read_to_end(&mut buf)
        .map_err(|e| failure(format!("remote range read failed: {e}")))?;
    if buf.len() as u64 != len {
        return Err(failure("remote range response length mismatch"));
    }
    Ok(buf)
}

#[cfg(unix)]
fn apply_unix_mode(path: &Path, unix_mode: Option<u32>) -> Result<()> {
    if let Some(raw_mode) = unix_mode {
        if (raw_mode & 0o111) != 0 {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(path)
                .map_err(|e| io_at(path, e))?
                .permissions();
            perms.set_mode(perms.mode() | 0o755);
            fs::set_permissions(path, perms).map_err(|e| io_at(path, e))?;
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_unix_mode(_path: &Path, _unix_mode: Option<u32>) -> Result<()> {
    Ok(())
}

fn fetch_patch_bytes(profile: &Path, patch: &BinaryPatch) -> Result<Vec<u8>> {
    let raw = if let Some(loopback_url) = index::fixture_range_url(profile, &patch.url)? {
        let client = index::range_client(true)?;
        let resp = client
            .get(&loopback_url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(index::network)?;
        let mut buf = Vec::new();
        resp.take(patch.bytes + 1)
            .read_to_end(&mut buf)
            .map_err(|e| failure(format!("cannot read fixture patch: {e}")))?;
        buf
    } else if let Some(patch_path) = index::fixture_patch_path(profile, &patch.url)? {
        let file = File::open(&patch_path).map_err(|e| io_at(&patch_path, e))?;
        let mut buf = Vec::new();
        file.take(patch.bytes + 1)
            .read_to_end(&mut buf)
            .map_err(|e| io_at(&patch_path, e))?;
        buf
    } else {
        let client = index::range_client(false)?;
        let resp = client
            .get(&patch.url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(index::network)?;
        let mut buf = Vec::new();
        resp.take(patch.bytes + 1)
            .read_to_end(&mut buf)
            .map_err(|e| failure(format!("cannot read remote patch: {e}")))?;
        buf
    };
    if raw.len() as u64 != patch.bytes {
        return Err(failure("AutoPacs binary patch byte length mismatch"));
    }
    let actual_sha = hex::encode(ring::digest::digest(&SHA256, &raw));
    if actual_sha != patch.sha256 {
        return Err(failure("AutoPacs binary patch SHA-256 mismatch"));
    }
    Ok(raw)
}

fn apply_zstd_patch(
    profile: &Path,
    patch: &BinaryPatch,
    old_file_path: &Path,
    output: &Path,
    expected_crc32: u32,
) -> Result<u64> {
    let old_bytes = fs::read(old_file_path).map_err(|e| io_at(old_file_path, e))?;
    let old_sha = hex::encode(ring::digest::digest(&SHA256, &old_bytes));
    if old_sha != patch.from_sha256 {
        return Err(failure("local base binary SHA-256 does not match patch from_sha256"));
    }
    let patch_bytes = fetch_patch_bytes(profile, patch)?;
    let mut decoder = zstd::stream::Decoder::with_dictionary(patch_bytes.as_slice(), &old_bytes)
        .map_err(|e| failure(format!("zstd patch decoder init failed: {e}")))?;
    let _ = decoder.window_log_max(31);
    let mut out_file = File::create_new(output).map_err(|e| io_at(output, e))?;
    let checked = copy_checked(&mut decoder, &mut out_file, patch.target_bytes);
    drop(out_file);
    let (bytes, sha) = match checked {
        Ok(res) => res,
        Err(e) => {
            let _ = fs::remove_file(output);
            return Err(failure(format!("zstd patch apply failed: {e}")));
        }
    };
    if bytes != patch.target_bytes || sha != patch.target_sha256 {
        let _ = fs::remove_file(output);
        return Err(failure("patched binary length or SHA-256 mismatch"));
    }
    let written = fs::read(output).map_err(|e| io_at(output, e))?;
    if crc32fast::hash(&written) != expected_crc32 {
        let _ = fs::remove_file(output);
        return Err(failure("patched binary CRC-32 mismatch"));
    }
    Ok(bytes)
}

fn try_stage_incremental(
    profile: &Path,
    old_version: &str,
    old_payload_dir: &Path,
    staging: &Path,
    artifact: &Artifact,
    progress: &mut dyn FnMut(InstallProgress),
) -> Result<Option<IncrementalStats>> {
    if artifact.filemap_url.is_none() || artifact.filemap_sha256.is_none() {
        return Ok(None);
    }
    let manifest_rel = artifact
        .manifest_path
        .strip_prefix("payload/")
        .expect("validated manifest path");
    let old_manifest_path = old_payload_dir.join(manifest_rel);
    if !old_manifest_path.is_file() {
        return Ok(None);
    }
    let old_manifest_bytes = match fs::read(&old_manifest_path) {
        Ok(b) => b,
        Err(_) => return Ok(None),
    };
    let old_manifest: Manifest = match serde_json::from_slice(&old_manifest_bytes) {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    let mut old_by_hash = BTreeMap::<(u64, String), String>::new();
    for f in old_manifest.files {
        if index::valid_path(&f.path) {
            old_by_hash.entry((f.bytes, f.sha256)).or_insert(f.path);
        }
    }

    let Some(fm_bytes) = fetch_filemap_bytes(profile, artifact)? else {
        return Ok(None);
    };
    let filemap: FileMap = serde_json::from_slice(&fm_bytes)
        .map_err(|e| failure(format!("invalid filemap JSON: {e}")))?;
    if filemap.schema != "auto-pacs-filemap/1"
        || filemap.zip_bytes != artifact.bytes
        || filemap.zip_sha256 != artifact.sha256
        || filemap.entries.len() > 10_000
    {
        return Err(failure("filemap identity does not match signed artifact"));
    }

    progress(InstallProgress::Extracting);
    let mut seen = BTreeSet::new();
    let mut staged_files = BTreeMap::new();
    let mut unpacked = 0u64;
    let mut to_download = Vec::<&FileMapEntry>::new();
    let mut reused_files = 0usize;
    let mut reused_bytes = 0u64;
    let mut patched_files = 0usize;
    let mut patched_bytes = 0u64;

    for entry in &filemap.entries {
        if !index::valid_path(&entry.path)
            || !entry.path.starts_with("payload/")
            || !seen.insert(entry.path.to_lowercase())
        {
            return Err(failure(format!("unsafe or duplicate filemap path: {}", entry.path)));
        }
        if entry.path == "payload"
            || [RECEIPT, TARGET_FILE, APP_STATE]
                .iter()
                .any(|name| entry.path.eq_ignore_ascii_case(&format!("payload/{name}")))
        {
            return Err(failure(format!("reserved filemap path: {}", entry.path)));
        }
        if !matches!(entry.method, 0 | 8)
            || !index::is_hex(&entry.sha256, 64)
            || entry
                .data_offset
                .checked_add(entry.compressed_size)
                .is_none_or(|end| end > artifact.bytes)
        {
            return Err(failure(format!("invalid filemap entry: {}", entry.path)));
        }
        unpacked = unpacked
            .checked_add(entry.uncompressed_size)
            .filter(|total| *total <= MAX_UNPACKED_BYTES)
            .ok_or_else(|| failure("filemap exceeds expanded size limit"))?;

        let relative = entry
            .path
            .strip_prefix("payload/")
            .expect("verified prefix")
            .to_owned();
        let output = staging.join(&entry.path);
        let parent = output.parent().expect("output has parent");
        fs::create_dir_all(parent).map_err(|e| io_at(parent, e))?;

        let mut reused = false;
        if entry.path != artifact.manifest_path {
            if let Some(old_rel) = old_by_hash.get(&(entry.uncompressed_size, entry.sha256.clone()))
            {
                let old_file_path = old_payload_dir.join(old_rel);
                if old_file_path.is_file() {
                    if let Ok(input) = File::open(&old_file_path) {
                        let mut out_file =
                            File::create_new(&output).map_err(|e| io_at(&output, e))?;
                        let copy_res =
                            copy_checked(input, &mut out_file, entry.uncompressed_size);
                        drop(out_file);
                        if let Ok((bytes, sha)) = copy_res {
                            if bytes == entry.uncompressed_size && sha == entry.sha256 {
                                apply_unix_mode(&output, entry.unix_mode)?;
                                staged_files.insert(relative.clone(), (bytes, sha));
                                reused_files += 1;
                                reused_bytes += bytes;
                                reused = true;
                            } else {
                                let _ = fs::remove_file(&output);
                            }
                        } else {
                            let _ = fs::remove_file(&output);
                        }
                    }
                }
            }
        }
        if !reused && entry.path != artifact.manifest_path {
            if let Some(patch) = artifact.patches.iter().find(|p| {
                p.from_version == old_version
                    && p.target_path == entry.path
                    && p.target_sha256 == entry.sha256
                    && p.target_bytes == entry.uncompressed_size
            }) {
                let old_file_path = old_payload_dir.join(&relative);
                if old_file_path.is_file() {
                    if let Ok(bytes) =
                        apply_zstd_patch(profile, patch, &old_file_path, &output, entry.crc32)
                    {
                        apply_unix_mode(&output, entry.unix_mode)?;
                        staged_files.insert(relative.clone(), (bytes, entry.sha256.clone()));
                        patched_files += 1;
                        patched_bytes += patch.bytes;
                        reused = true;
                    } else {
                        let _ = fs::remove_file(&output);
                    }
                }
            }
        }
        if !reused {
            to_download.push(entry);
        }
    }

    to_download.sort_by_key(|e| e.data_offset);
    let mut batches = Vec::<(u64, u64, Vec<&FileMapEntry>)>::new();
    for entry in to_download {
        let entry_end = entry.data_offset + entry.compressed_size;
        if let Some((b_start, b_end, list)) = batches.last_mut() {
            let new_end = (*b_end).max(entry_end);
            let gap = entry.data_offset.saturating_sub(*b_end);
            if gap <= MAX_RANGE_GAP_BYTES && new_end - *b_start <= MAX_COALESCED_RANGE_BYTES {
                *b_end = new_end;
                list.push(entry);
                continue;
            }
        }
        batches.push((entry.data_offset, entry_end, vec![entry]));
    }

    let mut downloaded_files = 0usize;
    let mut downloaded_bytes = 0u64;
    let total_download_bytes: u64 = batches.iter().map(|(s, e, _)| e - s).sum();
    progress(InstallProgress::Connecting {
        total: total_download_bytes,
    });
    for (b_start, b_end, entries) in batches {
        let span = b_end - b_start;
        let chunk = fetch_zip_range(profile, artifact, b_start, span)?;
        downloaded_bytes += chunk.len() as u64;
        progress(InstallProgress::Downloading {
            bytes: downloaded_bytes,
            total: total_download_bytes,
        });
        for entry in entries {
            let rel_start = (entry.data_offset - b_start) as usize;
            let rel_end = rel_start + entry.compressed_size as usize;
            let compressed = &chunk[rel_start..rel_end];
            let output = staging.join(&entry.path);
            let mut out_file = File::create_new(&output).map_err(|e| io_at(&output, e))?;
            let (bytes, sha) = if entry.method == 8 {
                let decoder = DeflateDecoder::new(compressed);
                copy_checked(decoder, &mut out_file, entry.uncompressed_size)
                    .map_err(|e| io_at(&output, e))?
            } else {
                copy_checked(compressed, &mut out_file, entry.uncompressed_size)
                    .map_err(|e| io_at(&output, e))?
            };
            drop(out_file);
            if bytes != entry.uncompressed_size || sha != entry.sha256 {
                let _ = fs::remove_file(&output);
                return Err(failure(format!(
                    "incremental entry checksum mismatch: {}",
                    entry.path
                )));
            }
            let written = fs::read(&output).map_err(|e| io_at(&output, e))?;
            if crc32fast::hash(&written) != entry.crc32 {
                let _ = fs::remove_file(&output);
                return Err(failure(format!(
                    "incremental entry CRC-32 mismatch: {}",
                    entry.path
                )));
            }
            apply_unix_mode(&output, entry.unix_mode)?;
            let relative = entry
                .path
                .strip_prefix("payload/")
                .expect("verified prefix")
                .to_owned();
            staged_files.insert(relative, (bytes, sha));
            downloaded_files += 1;
        }
    }

    progress(InstallProgress::Verifying);
    verify_staged_manifest(staging, artifact, &mut staged_files)?;
    Ok(Some(IncrementalStats {
        filemap_bytes: fm_bytes.len() as u64,
        reused_files,
        reused_bytes,
        patched_files,
        patched_bytes,
        downloaded_files,
        downloaded_bytes,
    }))
}

/// Stage under the destination volume so publishing the verified directory
/// is a single rename; the ZIP is removed before the directory becomes live.
pub fn install(
    profile: &Path,
    layout: &Layout,
    artifact: &Artifact,
    index_url: &str,
    _register_user_path: bool,
    progress: &mut dyn FnMut(InstallProgress),
) -> Result<(PathBuf, DownloadMode)> {
    let root = &layout.apps();
    let destination = root.join(&artifact.id);
    match fs::symlink_metadata(&destination) {
        Ok(_) => {
            return Err(failure(format!(
                "installation path already exists: {}",
                destination.display()
            )))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_at(&destination, e)),
    }
    let staging = tempfile::Builder::new()
        .prefix(".auto-stage-")
        .tempdir_in(root)
        .map_err(|e| io_at(root, e))?;
    let zip = staging.path().join("download.zip");
    let mode = download_zip(profile, &zip, artifact, progress)?;
    progress(InstallProgress::Extracting);
    extract_zip(&zip, staging.path(), artifact)?;
    fs::remove_file(&zip).map_err(|e| io_at(&zip, e))?;

    let entrypoint = artifact
        .entrypoint
        .strip_prefix("payload/")
        .expect("validated entrypoint")
        .to_owned();
    let receipt = Receipt {
        id: artifact.id.clone(),
        title: artifact.title.clone(),
        version: artifact.version.clone(),
        index_url: index_url.to_owned(),
        archive_sha256: artifact.sha256.clone(),
        entrypoint,
        previous_version: None,
    };
    let payload = staging.path().join("payload");
    app_executable(&payload, &receipt.entrypoint).map_err(|e| io_at(&payload, e))?;
    let record_path = payload.join(RECEIPT);
    let record = serde_json::to_vec(&receipt).map_err(|e| failure(e.to_string()))?;
    let mut file = File::create_new(&record_path).map_err(|e| io_at(&record_path, e))?;
    file.write_all(&record)
        .and_then(|_| file.sync_all())
        .map_err(|e| io_at(&record_path, e))?;
    drop(file);
    progress(InstallProgress::Activating);
    let target = payload.join(TARGET_FILE);
    let mut marker = File::create_new(&target).map_err(|e| io_at(&target, e))?;
    marker
        .write_all(receipt.entrypoint.as_bytes())
        .and_then(|_| marker.sync_all())
        .map_err(|e| io_at(&target, e))?;
    drop(marker);
    #[cfg(windows)]
    {
        stop_before_activate_for_test(staging.path())?;
        super::windows::activate(
            layout,
            &artifact.id,
            &payload,
            &destination,
            _register_user_path,
        )?;
    }
    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let entry_path = payload.join(&receipt.entrypoint);
            let mut perms = fs::metadata(&entry_path)
                .map_err(|e| io_at(&entry_path, e))?
                .permissions();
            perms.set_mode(perms.mode() | 0o755);
            fs::set_permissions(&entry_path, perms).map_err(|e| io_at(&entry_path, e))?;
            stop_before_activate_for_test(staging.path())?;
            super::unix::activate(layout, &artifact.id, &payload, &destination)?;
            super::unix::write_desktop_entry(
                layout,
                &artifact.id,
                &artifact.title,
                artifact.title_zh.as_deref(),
                &artifact.summary,
                artifact.icon.as_deref(),
                artifact.category.as_deref(),
                &artifact.version,
            )?;
        }
        #[cfg(not(unix))]
        {
            stop_before_activate_for_test(staging.path())?;
            fs::rename(&payload, &destination).map_err(|e| io_at(&destination, e))?;
        }
    }
    Ok((destination, mode))
}

fn dir_basename(rel: &str) -> Option<&str> {
    if rel.is_empty() {
        return None;
    }
    rel.rsplit('/').next().filter(|s| !s.is_empty())
}

fn cleanup_old_versions(versions_dir: &Path, keep_active: &str, keep_prev: Option<&str>, keep_prev_rel: Option<&str>) {
    let prev_dir_name = keep_prev_rel.and_then(dir_basename);
    let Ok(entries) = fs::read_dir(versions_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str == keep_active
            || keep_prev == Some(name_str)
            || prev_dir_name == Some(name_str)
            || name_str.starts_with(".auto-stage-")
        {
            continue;
        }
        // Best-effort: skip locked directories belonging to still-running processes.
        let _ = fs::remove_dir_all(entry.path());
    }
}

/// Update an existing AutoPacs app into an isolated `versions/<new_ver>/` directory
/// and atomically swap `.auto-app-state.json`, `.auto-launch-target`, and
/// `.auto-install.json`. Running older versions remain untouched and unlocked.
pub fn update(
    profile: &Path,
    layout: &Layout,
    artifact: &Artifact,
    index_url: &str,
    _register_user_path: bool,
    progress: &mut dyn FnMut(InstallProgress),
) -> Result<(PathBuf, DownloadMode, Option<String>)> {
    let destination = layout.apps().join(&artifact.id);
    let old_receipt: Receipt = index::read_json(&destination.join(RECEIPT))?.ok_or_else(|| {
        InstallError::new(
            Code::CorruptState,
            format!("missing AutoPacs receipt at {}", destination.display()),
        )
    })?;
    if old_receipt.id != artifact.id {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("mismatched AutoPacs receipt at {}", destination.display()),
        ));
    }
    let old_state: Option<AppState> = index::read_json(&destination.join(APP_STATE))?;
    let prev_version = old_receipt.version.clone();
    let prev_rel = old_state
        .as_ref()
        .map(|s| s.active_rel.clone())
        .unwrap_or_default();
    let prev_entrypoint = old_receipt.entrypoint.clone();
    let prev_sha = old_receipt.archive_sha256.clone();

    let versions_dir = destination.join(VERSIONS_DIR);
    fs::create_dir_all(&versions_dir).map_err(|e| io_at(&versions_dir, e))?;
    let staging = tempfile::Builder::new()
        .prefix(".auto-stage-")
        .tempdir_in(&versions_dir)
        .map_err(|e| io_at(&versions_dir, e))?;
    let old_payload_dir = if prev_rel.is_empty() {
        destination.clone()
    } else {
        destination.join(&prev_rel)
    };
    let (mode, incremental_note) =
        match try_stage_incremental(profile, &prev_version, &old_payload_dir, staging.path(), artifact, progress) {
            Ok(Some(stats)) => {
                let wire_bytes = stats.filemap_bytes + stats.patched_bytes + stats.downloaded_bytes;
                let saved_pct = if artifact.bytes > 0 && artifact.bytes > wire_bytes {
                    (artifact.bytes - wire_bytes) as f64 * 100.0 / artifact.bytes as f64
                } else {
                    0.0
                };
                (
                    DownloadMode::Single,
                    Some(format!(
                        "Incremental update reused {} files ({} bytes) locally, patched {} files ({} bytes), downloaded {} files ({} bytes) via HTTP Range (wire {} / {} bytes, saved {:.1}%).",
                        stats.reused_files,
                        stats.reused_bytes,
                        stats.patched_files,
                        stats.patched_bytes,
                        stats.downloaded_files,
                        stats.downloaded_bytes,
                        wire_bytes,
                        artifact.bytes,
                        saved_pct
                    )),
                )
            }
            Ok(None) | Err(_) => {
                let _ = fs::remove_dir_all(staging.path().join("payload"));
                let zip = staging.path().join("download.zip");
                let _ = fs::remove_file(&zip);
                let mode = download_zip(profile, &zip, artifact, progress)?;
                progress(InstallProgress::Extracting);
                extract_zip(&zip, staging.path(), artifact)?;
                fs::remove_file(&zip).map_err(|e| io_at(&zip, e))?;
                (mode, None)
            }
        };

    let raw_entrypoint = artifact
        .entrypoint
        .strip_prefix("payload/")
        .expect("validated entrypoint")
        .to_owned();
    let payload = staging.path().join("payload");
    app_executable(&payload, &raw_entrypoint).map_err(|e| io_at(&payload, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let entry_path = payload.join(&raw_entrypoint);
        let mut perms = fs::metadata(&entry_path)
            .map_err(|e| io_at(&entry_path, e))?
            .permissions();
        perms.set_mode(perms.mode() | 0o755);
        fs::set_permissions(&entry_path, perms).map_err(|e| io_at(&entry_path, e))?;
    }

    let local_receipt = Receipt {
        id: artifact.id.clone(),
        title: artifact.title.clone(),
        version: artifact.version.clone(),
        index_url: index_url.to_owned(),
        archive_sha256: artifact.sha256.clone(),
        entrypoint: raw_entrypoint.clone(),
        previous_version: Some(prev_version.clone()),
    };
    let local_record = serde_json::to_vec(&local_receipt).map_err(|e| failure(e.to_string()))?;
    replace_file_atomic(&payload.join(RECEIPT), &local_record)?;

    progress(InstallProgress::Activating);
    let _lock = ProfileLock::acquire(&layout.root.join(".auto-pacs.lock"), LOCK_TIMEOUT)?;
    #[cfg(windows)]
    super::windows::ensure_launcher(layout, &artifact.id, _register_user_path)?;
    #[cfg(unix)]
    super::unix::ensure_launcher(layout, &artifact.id)?;

    let target_version_dir = versions_dir.join(&artifact.version);
    if target_version_dir.exists() {
        let parked = versions_dir.join(format!(
            ".auto-old-{}-{}",
            artifact.version,
            std::process::id()
        ));
        let parked_final = if parked.exists() {
            versions_dir.join(format!(
                ".auto-old-{}-{}-{}",
                artifact.version,
                std::process::id(),
                crate::util::now_ms()
            ))
        } else {
            parked
        };
        fs::rename(&target_version_dir, &parked_final).map_err(|e| io_at(&target_version_dir, e))?;
        let _ = fs::remove_dir_all(&parked_final);
    }
    fs::rename(&payload, &target_version_dir).map_err(|e| io_at(&target_version_dir, e))?;

    let active_rel = format!("{VERSIONS_DIR}/{}", artifact.version);
    let active_entrypoint = format!("{active_rel}/{raw_entrypoint}");
    let new_state = AppState {
        schema: 1,
        id: artifact.id.clone(),
        active_version: artifact.version.clone(),
        active_rel,
        active_entrypoint: active_entrypoint.clone(),
        active_archive_sha256: artifact.sha256.clone(),
        previous_version: Some(prev_version.clone()),
        previous_rel: Some(prev_rel.clone()),
        previous_entrypoint: Some(prev_entrypoint),
        previous_archive_sha256: Some(prev_sha),
    };
    let state_bytes = serde_json::to_vec(&new_state).map_err(|e| failure(e.to_string()))?;
    replace_file_atomic(&destination.join(APP_STATE), &state_bytes)?;
    replace_file_atomic(&destination.join(TARGET_FILE), active_entrypoint.as_bytes())?;

    let root_receipt = Receipt {
        id: artifact.id.clone(),
        title: artifact.title.clone(),
        version: artifact.version.clone(),
        index_url: index_url.to_owned(),
        archive_sha256: artifact.sha256.clone(),
        entrypoint: active_entrypoint,
        previous_version: Some(prev_version.clone()),
    };
    let root_record = serde_json::to_vec(&root_receipt).map_err(|e| failure(e.to_string()))?;
    replace_file_atomic(&destination.join(RECEIPT), &root_record)?;
    #[cfg(unix)]
    super::unix::write_desktop_entry(
        layout,
        &artifact.id,
        &artifact.title,
        artifact.title_zh.as_deref(),
        &artifact.summary,
        artifact.icon.as_deref(),
        artifact.category.as_deref(),
        &artifact.version,
    )?;

    cleanup_old_versions(&versions_dir, &artifact.version, Some(&prev_version), Some(&prev_rel));
    Ok((destination, mode, incremental_note))
}

/// Remove only the managed app directory (`apps/<id>`) and our launcher shim.
/// User configuration, history, and documents stored outside `apps/<id>` are preserved.
pub fn uninstall(layout: &Layout, id: &str) -> Result<PathBuf> {
    if !index::is_id(id) {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "invalid AutoPacs package ID",
        ));
    }
    let _lock = ProfileLock::acquire(&layout.root.join(".auto-pacs.lock"), LOCK_TIMEOUT)?;
    let destination = layout.apps().join(id);
    let receipt: Receipt = index::read_json(&destination.join(RECEIPT))?.ok_or_else(|| {
        InstallError::new(
            Code::CorruptState,
            format!("missing AutoPacs receipt at {}", destination.display()),
        )
    })?;
    if receipt.id != id {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("mismatched AutoPacs receipt at {}", destination.display()),
        ));
    }
    #[cfg(unix)]
    {
        super::unix::remove_launcher(layout, id)?;
        super::unix::remove_desktop_entry(layout, id)?;
    }
    #[cfg(windows)]
    super::windows::remove_launcher(layout, id)?;
    fs::remove_dir_all(&destination).map_err(|e| io_at(&destination, e))?;
    Ok(destination)
}

/// Atomically switch an updated AutoPacs app back to its recorded `previous_version`.
pub fn rollback(layout: &Layout, id: &str) -> Result<RollbackReceipt> {
    if !index::is_id(id) {
        return Err(InstallError::new(
            Code::InvalidArgument,
            "invalid AutoPacs package ID",
        ));
    }
    let _lock = ProfileLock::acquire(&layout.root.join(".auto-pacs.lock"), LOCK_TIMEOUT)?;
    let destination = layout.apps().join(id);
    let state: AppState = index::read_json(&destination.join(APP_STATE))?.ok_or_else(|| {
        InstallError::new(
            Code::UnsupportedAction,
            format!("`{id}` has no previous version available to roll back to"),
        )
    })?;
    let current_receipt: Receipt = index::read_json(&destination.join(RECEIPT))?.ok_or_else(|| {
        InstallError::new(
            Code::CorruptState,
            format!("missing AutoPacs receipt at {}", destination.display()),
        )
    })?;
    if state.id != id || current_receipt.id != id {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("corrupt AutoPacs state at {}", destination.display()),
        ));
    }
    let (Some(prev_version), Some(prev_rel), Some(prev_entrypoint), Some(prev_sha)) = (
        state.previous_version.clone(),
        state.previous_rel.clone(),
        state.previous_entrypoint.clone(),
        state.previous_archive_sha256.clone(),
    ) else {
        return Err(InstallError::new(
            Code::UnsupportedAction,
            format!("`{id}` has no previous version available to roll back to"),
        ));
    };
    if !index::valid_path(&prev_entrypoint) || !index::is_hex(&prev_sha, 64) {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("invalid rollback metadata for `{id}`"),
        ));
    }
    let prev_exe =
        app_executable(&destination, &prev_entrypoint).map_err(|e| io_at(&destination, e))?;
    if !prev_exe.is_file() {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("previous version entrypoint is missing: {}", prev_exe.display()),
        ));
    }
    let canon_dir = fs::canonicalize(&destination).map_err(|e| io_at(&destination, e))?;
    let canon_exe = fs::canonicalize(&prev_exe).map_err(|e| io_at(&prev_exe, e))?;
    if !canon_exe.starts_with(&canon_dir) {
        return Err(InstallError::new(
            Code::CorruptState,
            format!("rollback entrypoint escapes install directory: {}", prev_exe.display()),
        ));
    }

    let from_version = state.active_version.clone();
    let swapped = AppState {
        schema: 1,
        id: id.to_owned(),
        active_version: prev_version.clone(),
        active_rel: prev_rel,
        active_entrypoint: prev_entrypoint.clone(),
        active_archive_sha256: prev_sha.clone(),
        previous_version: Some(state.active_version),
        previous_rel: Some(state.active_rel),
        previous_entrypoint: Some(state.active_entrypoint),
        previous_archive_sha256: Some(state.active_archive_sha256),
    };
    let state_bytes = serde_json::to_vec(&swapped).map_err(|e| failure(e.to_string()))?;
    replace_file_atomic(&destination.join(APP_STATE), &state_bytes)?;
    replace_file_atomic(&destination.join(TARGET_FILE), prev_entrypoint.as_bytes())?;

    let new_receipt = Receipt {
        id: current_receipt.id,
        title: current_receipt.title,
        version: prev_version.clone(),
        index_url: current_receipt.index_url,
        archive_sha256: prev_sha,
        entrypoint: prev_entrypoint.clone(),
        previous_version: Some(from_version.clone()),
    };
    let receipt_bytes = serde_json::to_vec(&new_receipt).map_err(|e| failure(e.to_string()))?;
    replace_file_atomic(&destination.join(RECEIPT), &receipt_bytes)?;
    #[cfg(unix)]
    super::unix::update_desktop_entry_version(layout, id, &prev_version)?;

    Ok(RollbackReceipt {
        schema_version: SCHEMA_VERSION,
        interface: Interface,
        id: id.to_owned(),
        package_id: id.to_owned(),
        provider: PROVIDER.into(),
        from_version,
        to_version: prev_version,
        install_path: destination,
        entrypoint: prev_entrypoint,
    })
}

fn stop_before_activate_for_test(staging: &Path) -> Result<()> {
    if std::env::var_os("AUTO_INSTALL_STATE_DIR").is_none() {
        return Ok(());
    }
    let Some(marker_path) = std::env::var_os("AUTO_PACS_TEST_STOP_BEFORE_ACTIVATE") else {
        return Ok(());
    };
    let marker_path = PathBuf::from(marker_path);
    let body = serde_json::json!({
        "pid": std::process::id(),
        "staging": staging.display().to_string(),
    });
    let bytes = serde_json::to_vec(&body).map_err(|e| failure(e.to_string()))?;
    crate::store::write_atomic(&marker_path, &bytes)?;
    for _ in 0..300 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err(failure("test stop-before-activate timed out"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_zip_does_not_write_outside_payload() {
        let staging = tempfile::tempdir().unwrap();
        let path = staging.path().join("fixture.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file(
            "payload/../escaped.txt",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"not an install file").unwrap();
        zip.finish().unwrap();
        let candidate = Artifact {
            id: "fixture".into(),
            title: "Fixture".into(),
            title_zh: None,
            summary: String::new(),
            icon: None,
            category: None,
            release_notes: None,
            keywords: Vec::new(),
            version: "1.0.0".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            source_commit: "0".repeat(40),
            url: String::new(),
            bytes: 0,
            sha256: String::new(),
            archive: "zip".into(),
            manifest_path: "payload/manifest.json".into(),
            entrypoint: "payload/entry.exe".into(),
            filemap_url: None,
            filemap_sha256: None,
            patches: Vec::new(),
            runtime_requirements: Vec::new(),
        };
        let err = extract_zip(&path, staging.path(), &candidate).unwrap_err();
        assert!(err.message.contains("unsafe"));
        assert!(!staging.path().join("escaped.txt").exists());
    }
}
