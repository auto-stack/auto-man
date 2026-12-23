//! PLAN-002 T-01/T-02: real-process CLI tests for AutoPacs V-02 and V-03.
//!
//! Exercises the real `auto` Core binary with signed local v1 envelopes and
//! local archive fixtures (passed through the exact same `verify`,
//! `accept_sequence`, archive extraction, manifest check, launcher activation,
//! task persistence, and crash reconciliation paths as production). No Cargo or
//! rustc subprocesses are ever launched here.

#![cfg(all(windows, target_arch = "x86_64"))]
#![cfg_attr(feature = "core", allow(dead_code))]

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use base64::prelude::*;
use ring::digest::{digest, SHA256};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

const AUTO: &str = env!("CARGO_BIN_EXE_auto");
const KEY_ID: &str = "plan002-test-key";
const TEST_COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

struct Sandbox {
    dir: PathBuf,
    state: PathBuf,
    localappdata: PathBuf,
    archives: PathBuf,
    index_path: PathBuf,
    arp_path: PathBuf,
    signer: Ed25519KeyPair,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "plan002-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = dir.join("state");
        let localappdata = dir.join("localappdata");
        let archives = dir.join("archives");
        let index_path = dir.join("index.json");
        let arp_path = dir.join("arp.json");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&localappdata).unwrap();
        fs::create_dir_all(&archives).unwrap();
        fs::write(&arp_path, r#"{"user":{},"machine":{}}"#).unwrap();

        let signer = Ed25519KeyPair::from_seed_unchecked(&[77; 32]).unwrap();
        let trust = json!({
            "key_id": KEY_ID,
            "public_key_b64": BASE64_STANDARD.encode(signer.public_key().as_ref()),
            "fixture_index": index_path,
            "fixture_archives": archives,
        });
        fs::write(state.join("pacs-trust.json"), serde_json::to_vec(&trust).unwrap()).unwrap();

        Self {
            dir,
            state,
            localappdata,
            archives,
            index_path,
            arp_path,
            signer,
        }
    }

    fn apps_dir(&self) -> PathBuf {
        self.localappdata.join("auto").join("apps")
    }

    fn bin_dir(&self) -> PathBuf {
        self.localappdata.join("auto").join("bin")
    }

    fn write_signed_index(&self, sequence: u64, expires_at: &str, artifacts: &[Value]) -> Vec<u8> {
        let payload = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index/1",
            "channel": "stable",
            "sequence": sequence,
            "expires_at": expires_at,
            "artifacts": artifacts,
        }))
        .unwrap();
        let sig = self.signer.sign(&payload);
        let envelope = serde_json::to_vec(&json!({
            "schema": "auto-pacs-index-envelope/1",
            "key_id": KEY_ID,
            "payload_b64": BASE64_STANDARD.encode(&payload),
            "signature_b64": BASE64_STANDARD.encode(sig.as_ref()),
        }))
        .unwrap();
        fs::write(&self.index_path, &envelope).unwrap();
        envelope
    }

    fn command(&self, args: &[String], extra: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(AUTO);
        cmd.args(args)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .env_remove("AUTO_PACS_PREVIEW")
            .env_remove("AUTO_INSTALL_CATALOG")
            .env_remove("AUTO_INSTALL_PROVIDER")
            .env_remove("CARGO_MANIFEST_DIR")
            .env_remove("AUTO_UI_TOOL_BIN")
            .env_remove("AUTO_UI_ROOT")
            .env("AUTO_INSTALL_STATE_DIR", &self.state)
            .env("LOCALAPPDATA", &self.localappdata)
            .env("AUTO_INSTALL_WINGET_ARP_FILE", &self.arp_path);
        for (k, v) in extra {
            cmd.env(k, v);
        }
        cmd
    }

    fn spawn_child(&self, args: &[&str], extra: &[(&str, &str)]) -> Child {
        let args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        self.command(&args, extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("spawn auto {args:?}: {e}"))
    }

    fn run_raw(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        let args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        self.command(&args, extra)
            .output()
            .unwrap_or_else(|e| panic!("run auto {args:?}: {e}"))
    }

    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> (i32, Value, String, String) {
        let t = Instant::now();
        let out = self.run_raw(args, extra);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let code = out.status.code().unwrap_or(-1);
        eprintln!("auto {} -> {} in {} ms", args.join(" "), code, t.elapsed().as_millis());
        let json = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
        (code, json, stdout, stderr)
    }

    fn expect_error(&self, args: &[&str], extra: &[(&str, &str)], expected_code: &str) -> Value {
        let (code, _, stdout, stderr) = self.run(args, extra);
        assert_eq!(code, 1, "expected exit 1 for {args:?}; stdout={stdout} stderr={stderr}");
        let doc: Value = serde_json::from_str(stderr.lines().last().unwrap_or(""))
            .unwrap_or_else(|e| panic!("stderr is not JSON for {args:?}: {e}: {stderr}"));
        assert_eq!(
            doc["error"]["code"].as_str(),
            Some(expected_code),
            "unexpected error for {args:?}: {doc}"
        );
        doc
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(digest(&SHA256, bytes))
}

fn sample_exe_bytes() -> Vec<u8> {
    let path = Path::new(r"C:\Windows\System32\whoami.exe");
    fs::read(path).expect("Windows whoami.exe exists")
}

fn make_valid_zip(dest: &Path, id: &str, version: &str, corrupt_manifest_hash: bool) -> (u64, String) {
    let exe_bytes = sample_exe_bytes();
    let exe_name = format!("{id}.exe");
    let exe_hash = if corrupt_manifest_hash {
        "f".repeat(64)
    } else {
        sha256_hex(&exe_bytes)
    };
    let manifest = serde_json::to_vec(&json!({
        "app": id,
        "version": version,
        "source_revision": TEST_COMMIT,
        "files": [
            {
                "path": exe_name,
                "bytes": exe_bytes.len() as u64,
                "sha256": exe_hash,
            }
        ]
    }))
    .unwrap();
    let mut writer = ZipWriter::new(File::create(dest).unwrap());
    let opts = SimpleFileOptions::default();
    writer.start_file(format!("payload/{id}.exe"), opts).unwrap();
    writer.write_all(&exe_bytes).unwrap();
    writer
        .start_file("payload/resources/release-manifest.json", opts)
        .unwrap();
    writer.write_all(&manifest).unwrap();
    writer.finish().unwrap();
    let zip_bytes = fs::read(dest).unwrap();
    (zip_bytes.len() as u64, sha256_hex(&zip_bytes))
}

fn make_escaping_zip(dest: &Path, id: &str, version: &str) -> (u64, String) {
    let exe_bytes = sample_exe_bytes();
    let manifest = serde_json::to_vec(&json!({
        "app": id,
        "version": version,
        "source_revision": TEST_COMMIT,
        "files": [
            {
                "path": format!("{id}.exe"),
                "bytes": exe_bytes.len() as u64,
                "sha256": sha256_hex(&exe_bytes),
            }
        ]
    }))
    .unwrap();
    let mut writer = ZipWriter::new(File::create(dest).unwrap());
    let opts = SimpleFileOptions::default();
    writer.start_file("payload/../escaped.txt", opts).unwrap();
    writer.write_all(b"escape").unwrap();
    writer.start_file(format!("payload/{id}.exe"), opts).unwrap();
    writer.write_all(&exe_bytes).unwrap();
    writer
        .start_file("payload/resources/release-manifest.json", opts)
        .unwrap();
    writer.write_all(&manifest).unwrap();
    writer.finish().unwrap();
    let zip_bytes = fs::read(dest).unwrap();
    (zip_bytes.len() as u64, sha256_hex(&zip_bytes))
}

fn artifact(
    id: &str,
    version: &str,
    summary: &str,
    os: &str,
    arch: &str,
    filename: &str,
    bytes: u64,
    sha256: &str,
) -> Value {
    json!({
        "id": id,
        "title": id,
        "summary": summary,
        "version": version,
        "os": os,
        "arch": arch,
        "repository_url": "https://github.com/auto-stack/auto-scape",
        "release_url": format!("https://github.com/auto-stack/auto-scape/releases/tag/v{version}"),
        "url": format!("https://github.com/auto-stack/auto-scape/releases/download/v{version}/{filename}"),
        "source_commit": TEST_COMMIT,
        "bytes": bytes,
        "sha256": sha256,
        "archive": "zip",
        "manifest_path": "payload/resources/release-manifest.json",
        "entrypoint": format!("payload/{id}.exe"),
        "runtime_requirements": [],
    })
}

fn tree_snapshot(root: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else if path.is_file() {
                let rel = path.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                out.insert(rel, sha256_hex(&fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn assert_active_autoscape_intact(
    s: &Sandbox,
    expected_files: &BTreeMap<String, String>,
    expected_seq: &[u8],
) {
    let (code, inv, _, stderr) = s.run(&["install", "inventory"], &[]);
    assert_eq!(code, 0, "inventory failed: {stderr}");
    let entries = inv["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "expected exactly 1 installed entry: {inv}");
    assert_eq!(entries[0]["provider"], "auto-pacs");
    assert_eq!(entries[0]["package_id"], "auto-scape");
    assert_eq!(entries[0]["version"], "0.1.0");
    assert_eq!(entries[0]["ownership"], "managed");
    assert_eq!(
        tree_snapshot(&s.apps_dir().join("auto-scape")),
        *expected_files,
        "active auto-scape directory was modified"
    );
    let seq_bytes = fs::read(s.state.join("pacs-stable-sequence.json")).unwrap();
    assert!(
        serde_json::from_slice::<Value>(&seq_bytes).unwrap()["sequence"]
            .as_u64()
            .unwrap()
            >= serde_json::from_slice::<Value>(expected_seq).unwrap()["sequence"]
                .as_u64()
                .unwrap(),
        "sequence file rolled back"
    );
}

#[test]
fn v02_positive_control_and_index_rejections_preserve_active_install() {
    let t = Instant::now();
    let s = Sandbox::new("v02-index");
    let zip_name = "auto-scape-0.1.0.zip";
    let (bytes, sha) = make_valid_zip(&s.archives.join(zip_name), "auto-scape", "0.1.0", false);
    let scape = artifact("auto-scape", "0.1.0", "Valid app", "windows", "x86_64", zip_name, bytes, &sha);

    // Positive control first: real catalog -> plan -> install -> inventory -> launcher.
    s.write_signed_index(2, "2030-01-01T00:00:00Z", std::slice::from_ref(&scape));
    let (code, cat, _, stderr) = s.run(&["install", "catalog"], &[]);
    assert_eq!(code, 0, "catalog failed: {stderr}");
    assert_eq!(cat["entries"][0]["id"], "auto-scape");
    assert_eq!(cat["entries"][0]["actions"], json!(["install"]));

    let (code, plan, _, stderr) = s.run(&["install", "plan", "--op", "install", "--id", "auto-scape"], &[]);
    assert_eq!(code, 0, "plan failed: {stderr}");
    assert_eq!(plan["target"]["provider"], "auto-pacs");
    assert_eq!(plan["target_version"], "0.1.0");

    let (code, task, _, stderr) = s.run(&["install", "auto-scape", "--yes"], &[]);
    assert_eq!(code, 0, "install failed: {stderr}");
    assert_eq!(task["state"], "succeeded");
    let app_dir = s.apps_dir().join("auto-scape");
    let launcher = s.bin_dir().join("auto-scape.exe");
    assert!(app_dir.join("auto-scape.exe").is_file());
    assert!(launcher.is_file());
    assert!(
        !fs::read_dir(s.apps_dir())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".zip")),
        "ZIP must be cleaned after install"
    );

    // Launcher forwards arguments and exit code.
    let direct_ok = Command::new(app_dir.join("auto-scape.exe")).output().unwrap();
    let launch_ok = Command::new(&launcher).output().unwrap();
    assert!(direct_ok.status.success());
    assert_eq!(launch_ok.status.code(), direct_ok.status.code());
    let direct_err = Command::new(app_dir.join("auto-scape.exe")).arg("/?invalidflag").output().unwrap();
    let launch_err = Command::new(&launcher).arg("/?invalidflag").output().unwrap();
    assert!(!direct_err.status.success());
    assert_eq!(launch_err.status.code(), direct_err.status.code());

    let expected_files = tree_snapshot(&app_dir);
    let seq_at_2 = fs::read(s.state.join("pacs-stable-sequence.json")).unwrap();
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_2);

    let other_name = "other-app-1.0.0.zip";
    let (other_bytes, other_sha) =
        make_valid_zip(&s.archives.join(other_name), "other-app", "1.0.0", false);
    let other_v1 = artifact("other-app", "1.0.0", "Other app", "windows", "x86_64", other_name, other_bytes, &other_sha);

    // Bad signature
    let mut bad_sig: Value =
        serde_json::from_slice(&s.write_signed_index(3, "2030-01-01T00:00:00Z", &[scape.clone(), other_v1.clone()]))
            .unwrap();
    let mut sig = BASE64_STANDARD.decode(bad_sig["signature_b64"].as_str().unwrap()).unwrap();
    sig[0] ^= 0xFF;
    bad_sig["signature_b64"] = BASE64_STANDARD.encode(sig).into();
    fs::write(&s.index_path, serde_json::to_vec(&bad_sig).unwrap()).unwrap();
    s.expect_error(&["install", "plan", "--op", "install", "--id", "other-app"], &[], "invalid_schema");
    assert_eq!(fs::read(s.state.join("pacs-stable-sequence.json")).unwrap(), seq_at_2);
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_2);

    // Expired index
    s.write_signed_index(3, "2020-01-01T00:00:00Z", &[scape.clone(), other_v1.clone()]);
    s.expect_error(&["install", "plan", "--op", "install", "--id", "other-app"], &[], "invalid_schema");
    assert_eq!(fs::read(s.state.join("pacs-stable-sequence.json")).unwrap(), seq_at_2);
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_2);

    // Regressed sequence
    s.write_signed_index(1, "2030-01-01T00:00:00Z", &[scape.clone(), other_v1.clone()]);
    s.expect_error(&["install", "plan", "--op", "install", "--id", "other-app"], &[], "state_changed");
    assert_eq!(fs::read(s.state.join("pacs-stable-sequence.json")).unwrap(), seq_at_2);
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_2);

    // Same sequence, different payload
    let scape_tampered = artifact("auto-scape", "0.1.0", "Modified summary", "windows", "x86_64", zip_name, bytes, &sha);
    s.write_signed_index(2, "2030-01-01T00:00:00Z", &[scape_tampered, other_v1.clone()]);
    s.expect_error(&["install", "plan", "--op", "install", "--id", "other-app"], &[], "state_changed");
    assert_eq!(fs::read(s.state.join("pacs-stable-sequence.json")).unwrap(), seq_at_2);
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_2);

    // Incompatible target
    let linux_only = artifact("linux-only", "1.0.0", "Linux only", "linux", "aarch64", other_name, other_bytes, &other_sha);
    s.write_signed_index(3, "2030-01-01T00:00:00Z", &[scape.clone(), linux_only]);
    s.expect_error(&["install", "plan", "--op", "install", "--id", "linux-only"], &[], "platform_unsupported");
    let seq_at_3 = fs::read(s.state.join("pacs-stable-sequence.json")).unwrap();
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_3);

    // Stale plan when index advances before submit
    s.write_signed_index(4, "2030-01-01T00:00:00Z", &[scape.clone(), other_v1]);
    let (code, stale_plan, _, stderr) = s.run(&["install", "plan", "--op", "install", "--id", "other-app"], &[]);
    assert_eq!(code, 0, "plan other-app failed: {stderr}");
    let stale_plan_id = stale_plan["plan_id"].as_str().unwrap();

    let other_v2_name = "other-app-1.0.1.zip";
    let (other_v2_bytes, other_v2_sha) =
        make_valid_zip(&s.archives.join(other_v2_name), "other-app", "1.0.1", false);
    let other_v2 = artifact(
        "other-app",
        "1.0.1",
        "Other app v2",
        "windows",
        "x86_64",
        other_v2_name,
        other_v2_bytes,
        &other_v2_sha,
    );
    s.write_signed_index(5, "2030-01-01T00:00:00Z", &[scape, other_v2]);
    s.expect_error(&["install", "submit", "--plan", stale_plan_id], &[], "state_changed");
    assert!(!s.apps_dir().join("other-app").exists());
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_3);

    eprintln!("v02_index_rejections {} ms", t.elapsed().as_millis());
}

#[test]
fn v02_corrupt_archive_manifest_and_escaping_zip_reject_before_activation() {
    let t = Instant::now();
    let s = Sandbox::new("v02-archive");
    let zip_name = "auto-scape-0.1.0.zip";
    let (bytes, sha) = make_valid_zip(&s.archives.join(zip_name), "auto-scape", "0.1.0", false);
    let scape = artifact("auto-scape", "0.1.0", "Valid app", "windows", "x86_64", zip_name, bytes, &sha);

    s.write_signed_index(1, "2030-01-01T00:00:00Z", std::slice::from_ref(&scape));
    let (code, task, _, stderr) = s.run(&["install", "auto-scape", "--yes"], &[]);
    assert_eq!(code, 0, "positive control install failed: {stderr}");
    assert_eq!(task["state"], "succeeded");
    let expected_files = tree_snapshot(&s.apps_dir().join("auto-scape"));
    let seq_at_1 = fs::read(s.state.join("pacs-stable-sequence.json")).unwrap();

    // 1) Corrupted archive digest/length
    let bad_digest_name = "bad-digest-1.0.0.zip";
    let (bad_bytes, _) = make_valid_zip(&s.archives.join(bad_digest_name), "bad-digest", "1.0.0", false);
    let bad_digest = artifact(
        "bad-digest",
        "1.0.0",
        "Bad digest",
        "windows",
        "x86_64",
        bad_digest_name,
        bad_bytes,
        &"a".repeat(64),
    );
    s.write_signed_index(2, "2030-01-01T00:00:00Z", &[scape.clone(), bad_digest]);
    let (code, task, _, stderr) = s.run(&["install", "bad-digest", "--yes"], &[]);
    assert_eq!(code, 1, "bad-digest should fail: {stderr}");
    assert_eq!(task["state"], "failed");
    assert_eq!(task["failure"]["code"], "provider_failed");
    assert!(!s.apps_dir().join("bad-digest").exists());
    assert!(!s.bin_dir().join("bad-digest.exe").exists());
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_1);

    // 2) Corrupted manifest checksum inside a ZIP whose archive SHA-256 matches index
    let bad_manifest_name = "bad-manifest-1.0.0.zip";
    let (bm_bytes, bm_sha) =
        make_valid_zip(&s.archives.join(bad_manifest_name), "bad-manifest", "1.0.0", true);
    let bad_manifest = artifact(
        "bad-manifest",
        "1.0.0",
        "Bad manifest",
        "windows",
        "x86_64",
        bad_manifest_name,
        bm_bytes,
        &bm_sha,
    );
    s.write_signed_index(3, "2030-01-01T00:00:00Z", &[scape.clone(), bad_manifest]);
    let (code, task, _, stderr) = s.run(&["install", "bad-manifest", "--yes"], &[]);
    assert_eq!(code, 1, "bad-manifest should fail: {stderr}");
    assert_eq!(task["state"], "failed");
    assert_eq!(task["failure"]["code"], "provider_failed");
    assert!(!s.apps_dir().join("bad-manifest").exists());
    assert!(!s.bin_dir().join("bad-manifest.exe").exists());
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_1);

    // 3) Escaping ZIP (zip-slip) whose archive SHA-256 matches index
    let esc_name = "escape-app-1.0.0.zip";
    let (esc_bytes, esc_sha) = make_escaping_zip(&s.archives.join(esc_name), "escape-app", "1.0.0");
    let escape_app = artifact(
        "escape-app",
        "1.0.0",
        "Escaping zip",
        "windows",
        "x86_64",
        esc_name,
        esc_bytes,
        &esc_sha,
    );
    s.write_signed_index(4, "2030-01-01T00:00:00Z", &[scape, escape_app]);
    let (code, task, _, stderr) = s.run(&["install", "escape-app", "--yes"], &[]);
    assert_eq!(code, 1, "escape-app should fail: {stderr}");
    assert_eq!(task["state"], "failed");
    assert_eq!(task["failure"]["code"], "provider_failed");
    assert!(!s.apps_dir().join("escape-app").exists());
    assert!(!s.apps_dir().join("escaped.txt").exists());
    assert!(!s.localappdata.join("auto").join("escaped.txt").exists());
    assert!(!s.bin_dir().join("escape-app.exe").exists());
    assert_active_autoscape_intact(&s, &expected_files, &seq_at_1);

    eprintln!("v02_archive_rejections {} ms", t.elapsed().as_millis());
}

#[test]
fn v03_crash_after_staging_before_activation_reconciles_and_retries_cleanly() {
    let t = Instant::now();
    let s = Sandbox::new("v03-crash");
    let zip_name = "auto-scape-0.1.0.zip";
    let (bytes, sha) = make_valid_zip(&s.archives.join(zip_name), "auto-scape", "0.1.0", false);
    let scape = artifact("auto-scape", "0.1.0", "Valid app", "windows", "x86_64", zip_name, bytes, &sha);
    s.write_signed_index(1, "2030-01-01T00:00:00Z", &[scape]);

    let marker = s.dir.join("stop-marker.json");
    let marker_str = marker.display().to_string();
    let mut child = s.spawn_child(
        &["install", "auto-scape", "--yes"],
        &[("AUTO_PACS_TEST_STOP_BEFORE_ACTIVATE", &marker_str)],
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(marker.exists(), "stop marker was not created before timeout");
    let marker_doc: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    let staging_path = PathBuf::from(marker_doc["staging"].as_str().unwrap());
    assert!(staging_path.is_dir(), "staging dir should exist before activation");
    assert!(!s.apps_dir().join("auto-scape").exists(), "app must not be activated yet");

    let tasks_before: Value =
        serde_json::from_slice(&fs::read(s.state.join("tasks.json")).unwrap()).unwrap();
    assert_eq!(tasks_before["tasks"][0]["task"]["state"], "running");

    // Simulate abrupt process crash before activation.
    child.kill().unwrap();
    let _ = child.wait().unwrap();

    // Reopen CLI: inventory is empty and `run` reconciles incomplete task to interrupted.
    let (code, inv, _, stderr) = s.run(&["install", "inventory"], &[]);
    assert_eq!(code, 0, "inventory after crash failed: {stderr}");
    assert_eq!(inv["entries"].as_array().unwrap().len(), 0);

    let (code, reconciled, _, stderr) = s.run(&["install", "run"], &[]);
    assert_eq!(code, 1, "reconciled interrupted task exits 1: {stderr}");
    let tasks_mid = reconciled["tasks"].as_array().unwrap();
    assert_eq!(tasks_mid.len(), 1);
    assert_eq!(tasks_mid[0]["state"], "interrupted");

    // Retry succeeds and leaves only ONE valid installation and ONE succeeded record.
    let (code, retry_task, _, stderr) = s.run(&["install", "auto-scape", "--yes"], &[]);
    assert_eq!(code, 0, "retry install failed: {stderr}");
    assert_eq!(retry_task["state"], "succeeded");

    let (code, inv_after, _, stderr) = s.run(&["install", "inventory"], &[]);
    assert_eq!(code, 0, "inventory after retry failed: {stderr}");
    let entries = inv_after["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["package_id"], "auto-scape");
    assert_eq!(entries[0]["version"], "0.1.0");
    assert_eq!(entries[0]["ownership"], "managed");
    assert!(entries[0]["install_path"].as_str().is_some());

    let (code, all_tasks, _, stderr) = s.run(&["install", "tasks"], &[]);
    assert_eq!(code, 0, "tasks readback failed: {stderr}");
    let states: Vec<&str> = all_tasks["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["state"].as_str().unwrap())
        .collect();
    assert_eq!(states.iter().filter(|s| **s == "interrupted").count(), 1);
    assert_eq!(states.iter().filter(|s| **s == "succeeded").count(), 1);

    eprintln!("v03_crash_recovery {} ms", t.elapsed().as_millis());
}

#[test]
fn v03_concurrent_duplicate_submit_produces_one_task_and_one_install() {
    let t = Instant::now();
    let s = Sandbox::new("v03-concurrent");
    let zip_name = "auto-scape-0.1.0.zip";
    let (bytes, sha) = make_valid_zip(&s.archives.join(zip_name), "auto-scape", "0.1.0", false);
    let scape = artifact("auto-scape", "0.1.0", "Valid app", "windows", "x86_64", zip_name, bytes, &sha);
    s.write_signed_index(1, "2030-01-01T00:00:00Z", &[scape]);

    let (code, plan, _, stderr) = s.run(&["install", "plan", "--op", "install", "--id", "auto-scape"], &[]);
    assert_eq!(code, 0, "plan failed: {stderr}");
    let plan_id = plan["plan_id"].as_str().unwrap().to_string();

    let args = vec![
        "install".to_string(),
        "submit".to_string(),
        "--plan".to_string(),
        plan_id,
        "--key".to_string(),
        "pacs-dup-key".to_string(),
    ];
    let (oa, ob) = std::thread::scope(|scope| {
        let a = scope.spawn(|| s.command(&args, &[]).output().unwrap());
        let b = scope.spawn(|| s.command(&args, &[]).output().unwrap());
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(oa.status.success(), "submit A failed: {}", String::from_utf8_lossy(&oa.stderr));
    assert!(ob.status.success(), "submit B failed: {}", String::from_utf8_lossy(&ob.stderr));
    let va: Value = serde_json::from_slice(&oa.stdout).unwrap();
    let vb: Value = serde_json::from_slice(&ob.stdout).unwrap();
    assert_eq!(va["task_id"], vb["task_id"]);
    let mut statuses = vec![
        va["status"].as_str().unwrap().to_string(),
        vb["status"].as_str().unwrap().to_string(),
    ];
    statuses.sort();
    assert_eq!(statuses, vec!["created".to_string(), "existing".to_string()]);

    let (code, tasks, _, stderr) = s.run(&["install", "tasks"], &[]);
    assert_eq!(code, 0, "tasks failed: {stderr}");
    let list = tasks["tasks"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["state"], "succeeded");

    let (code, inv, _, stderr) = s.run(&["install", "inventory"], &[]);
    assert_eq!(code, 0, "inventory failed: {stderr}");
    let entries = inv["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["package_id"], "auto-scape");

    eprintln!("v03_concurrent_submit {} ms", t.elapsed().as_millis());
}
