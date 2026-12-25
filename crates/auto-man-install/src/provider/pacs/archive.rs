use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use auto_get_download::publish::ExpectedChecksum;
use auto_get_download::{download_file, DownloadEvent, DownloadMode, DownloadRequest, Source};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use super::index::{self, Artifact};
use super::launcher_target::{app_executable, TARGET_FILE};
use super::layout::Layout;
use crate::contract::{Code, InstallError, Result};
use crate::provider::InstallProgress;

pub const RECEIPT: &str = ".auto-install.json";
const MAX_UNPACKED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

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

#[derive(Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub title: String,
    pub version: String,
    pub index_url: String,
    pub archive_sha256: String,
    pub entrypoint: String,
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
            || [RECEIPT, TARGET_FILE]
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
        }
        #[cfg(not(unix))]
        {
            stop_before_activate_for_test(staging.path())?;
            fs::rename(&payload, &destination).map_err(|e| io_at(&destination, e))?;
        }
    }
    Ok((destination, mode))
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
            runtime_requirements: Vec::new(),
        };
        let err = extract_zip(&path, staging.path(), &candidate).unwrap_err();
        assert!(err.message.contains("unsafe"));
        assert!(!staging.path().join("escaped.txt").exists());
    }
}
