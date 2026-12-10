use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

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
    mut progress: impl FnMut(u64),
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
        progress(bytes);
    }
    Ok((bytes, hex::encode(hash.finish())))
}

fn verify_zip(
    path: &Path,
    artifact: &Artifact,
    progress: &mut dyn FnMut(InstallProgress),
) -> Result<()> {
    let total = artifact.bytes;
    progress(InstallProgress::Connecting { total });
    let response = index::client()?
        .get(&artifact.url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(index::network)?;
    let mut file = File::create_new(path).map_err(|e| io_at(path, e))?;
    progress(InstallProgress::Downloading { bytes: 0, total });
    let (bytes, hash) = copy_checked(response, &mut file, total, |bytes| {
        progress(InstallProgress::Downloading { bytes, total });
    })
    .map_err(|e| {
        if let Some(network) = e
            .get_ref()
            .and_then(|source| source.downcast_ref::<reqwest::Error>())
        {
            let message = if network.is_timeout() {
                "Download from github.com timed out while receiving the ZIP"
            } else {
                "Connection to github.com was interrupted while receiving the ZIP"
            };
            InstallError::new(Code::ProviderUnavailable, message)
        } else {
            io_at(path, e)
        }
    })?;
    progress(InstallProgress::Verifying);
    if bytes != artifact.bytes || hash != artifact.sha256 {
        return Err(failure(
            "downloaded ZIP does not match the signed length and SHA-256",
        ));
    }
    file.sync_all().map_err(|e| io_at(path, e))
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
        let mode = entry.unix_mode().unwrap_or(0) & 0o170000;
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
        let file =
            copy_checked(entry, &mut output_file, size, |_| {}).map_err(|e| io_at(&output, e))?;
        if file.0 != size {
            return Err(failure(format!("truncated ZIP entry {relative}")));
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
    layout: &Layout,
    artifact: &Artifact,
    index_url: &str,
    _register_user_path: bool,
    progress: &mut dyn FnMut(InstallProgress),
) -> Result<PathBuf> {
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
    verify_zip(&zip, artifact, progress)?;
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
    #[cfg(windows)]
    {
        let target = payload.join(TARGET_FILE);
        let mut marker = File::create_new(&target).map_err(|e| io_at(&target, e))?;
        marker
            .write_all(receipt.entrypoint.as_bytes())
            .and_then(|_| marker.sync_all())
            .map_err(|e| io_at(&target, e))?;
        drop(marker);
        super::windows::activate(
            layout,
            &artifact.id,
            &payload,
            &destination,
            _register_user_path,
        )?;
    }
    #[cfg(not(windows))]
    fs::rename(&payload, &destination).map_err(|e| io_at(&destination, e))?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_progress_counts_bytes_written() {
        let data = vec![7; 128 * 1024 + 3];
        let mut received = Vec::new();
        let mut written = Vec::new();
        let (size, _) = copy_checked(&data[..], &mut written, data.len() as u64, |bytes| {
            received.push(bytes)
        })
        .unwrap();
        assert_eq!(received, [65_536, 131_072, size]);
        assert_eq!(written, data);
    }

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
            summary: String::new(),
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
