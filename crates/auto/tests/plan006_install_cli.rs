//! PLAN-006 T-02: real-process CLI driver for `auto install` (V-07).
//!
//! Drives the real `auto` binary through catalog/plan/submit/task against a
//! temporary catalog, a temporary state directory and the scripted
//! `fake-host` (prepared by the normal test build; never compiled here).
//! `auto env install <file>` keeps its configuration-file route.

#![cfg_attr(feature = "core", allow(dead_code))]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::Instant;

use serde_json::Value;

const AUTO: &str = env!("CARGO_BIN_EXE_auto");

const CATALOG: &str = r#"{
  "schema": "auto-install-catalog/1",
  "revision": "cli-r1",
  "items": [
    {"id": "helix", "title": "Helix", "summary": "终端编辑器", "keywords": ["editor", "编辑器"],
     "item_kind": "application", "mappings": [
      {"provider": "nix", "package_id": "helix", "source": "nixpkgs", "scope": "user",
"support": {"install": true, "update": true, "uninstall": true}}]},
    {"id": "neovim", "title": "Neovim", "summary": "", "keywords": [], "item_kind": "application", "mappings": [
      {"provider": "nix", "package_id": "neovim", "scope": "system",
"support": {"install": false, "update": false, "uninstall": false}}]}
  ]
}"#;

/// The scripted host manager is prepared by
/// `cargo build -p auto-man-install --bin fake-host` (debug). A missing
/// binary is a preparation failure; the test never builds it.
fn fake_host() -> String {
    if let Some(p) = std::env::var_os("AUTO_INSTALL_FAKE_HOST") {
        return p.to_string_lossy().into_owned();
    }
    let mut p = PathBuf::from(AUTO);
    p.set_file_name(format!("fake-host{}", std::env::consts::EXE_SUFFIX));
    let p = p.display().to_string();
    assert!(std::path::Path::new(&p).is_file(), "preparation failure: {p} is not built");
    p
}

struct Sandbox {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

fn sandbox() -> Sandbox {
    let dir = std::env::temp_dir().join(format!(
        "plan006-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("catalog.json"), CATALOG).unwrap();
    let env = vec![
        ("AUTO_INSTALL_CATALOG".to_string(), dir.join("catalog.json").display().to_string()),
        ("AUTO_INSTALL_STATE_DIR".to_string(), dir.join("state").display().to_string()),
        ("AUTO_INSTALL_PROVIDER".to_string(), "nix".to_string()),
        ("AUTO_INSTALL_NIX_BIN".to_string(), fake_host()),
        ("AUTO_INSTALL_NIX_PROFILE".to_string(), dir.join("state").join("profile").display().to_string()),
        ("AUTO_INSTALL_DISTRO".to_string(), "autonix".to_string()),
    ];
    Sandbox { dir, env }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Sandbox {
    fn spawn(&self, args: &[String], extra: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(AUTO);
        cmd.args(args)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .env_remove("CARGO_MANIFEST_DIR")
            .env_remove("AUTO_UI_TOOL_BIN")
            .env_remove("AUTO_UI_ROOT");
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        for (k, v) in extra {
            cmd.env(k, v);
        }
        cmd.output().unwrap_or_else(|e| panic!("spawn auto {args:?}: {e}"))
    }

    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> (i32, Value, String, String) {
        let t = Instant::now();
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = self.spawn(&args, extra);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        eprintln!("auto {} -> {} in {} ms", args.join(" "), out.status.code().unwrap_or(-1), t.elapsed().as_millis());
        let json = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
        (out.status.code().unwrap_or(-1), json, stdout, stderr)
    }

    fn error(&self, args: &[&str], extra: &[(&str, &str)]) -> Value {
        let (code, _, _, stderr) = self.run(args, extra);
        assert_eq!(code, 1, "refused with exit 1: {stderr}");
        serde_json::from_str(stderr.lines().last().unwrap()).expect("error document on stderr")
    }
}

fn plan(s: &Sandbox, op: &str, id: &str) -> String {
    let (code, json, _, _) = s.run(&["install", "plan", "--op", op, "--id", id], &[]);
    assert_eq!(code, 0);
    json["plan_id"].as_str().unwrap().to_string()
}

#[test]
fn v07_core_auto_install_reports_versioned_documents() {
    let t = Instant::now();
    let s = sandbox();
    let (code, view, _, _) = s.run(&["install", "catalog", "编辑器"], &[]);
    assert_eq!(code, 0);
    assert_eq!(view["schema_version"], 1);
    assert_eq!(view["interface"], "auto.install/1");
    assert_eq!(view["catalog_revision"], "cli-r1");
    assert_eq!(view["platform"]["os"], std::env::consts::OS);
    assert_eq!(view["provider"], "nix");
    let helix = &view["entries"][0];
    assert_eq!(helix["id"], "helix");
    assert_eq!(helix["actions"], serde_json::json!(["install"]));

    let err = s.error(&["install", "plan", "--op", "install", "--id", "nope; rm -rf /"], &[]);
    assert_eq!(err["error"]["code"], "unknown_id");
    let err = s.error(&["install", "plan", "--op", "install", "--id", "helix", "--scope", "system"], &[]);
    assert_eq!(err["error"]["code"], "unsupported_scope");
    let err = s.error(&["install", "plan", "--op", "uninstall", "--id", "neovim"], &[]);
    assert_eq!(err["error"]["code"], "not_managed");
    let (code, _, _, _) = s.run(&["install", "plan", "--op", "rm", "--id", "helix"], &[]);
    assert_eq!(code, 2, "an unknown op is a usage error");
    eprintln!("v07a {} ms", t.elapsed().as_millis());
}

#[test]
fn v07_unknown_id_and_unreadable_host_never_write() {
    let t = Instant::now();
    let s = sandbox();
    s.error(&["install", "plan", "--op", "install", "--id", "missing"], &[("FAKE_HOST_FAIL", "1")]);
    assert!(!s.dir.join("state").join("profile").exists(), "an unknown id never reached the host manager");
    // A profile that does not exist yet is genuinely empty: nothing to read.
    let (code, inv, _, _) = s.run(&["install", "inventory"], &[("FAKE_HOST_FAIL", "1")]);
    assert_eq!((code, inv["entries"].as_array().unwrap().len()), (0, 0));
    // Once it exists, a refused read is an error and never an empty list.
    let p = plan(&s, "install", "helix");
    s.run(&["install", "submit", "--plan", &p], &[]);
    assert!(s.dir.join("state").join("profile").exists());
    let err = s.error(&["install", "inventory"], &[("FAKE_HOST_FAIL", "1")]);
    assert_eq!(err["error"]["code"], "read_failed");
    let err = s.error(&["install", "catalog"], &[("FAKE_HOST_FAIL", "1")]);
    assert_eq!(err["error"]["code"], "read_failed");
    let err = s.error(&["install", "plan", "--op", "uninstall", "--id", "helix"], &[("FAKE_HOST_FAIL", "1")]);
    assert_eq!(err["error"]["code"], "read_failed");
    eprintln!("v07b {} ms", t.elapsed().as_millis());
}

#[test]
fn v07_lifecycle_through_the_real_binary() {
    let t = Instant::now();
    let s = sandbox();
    let p = plan(&s, "install", "helix");
    let (code, receipt, _, _) = s.run(&["install", "submit", "--plan", &p], &[]);
    assert_eq!(code, 0);
    assert_eq!(receipt["status"], "created");
    assert_eq!(receipt["state"], "succeeded");
    let job = receipt["task_id"].as_str().unwrap().to_string();

    let (code, task, _, _) = s.run(&["install", "task", &job], &[]);
    assert_eq!(code, 0);
    assert_eq!(task["state"], "succeeded");
    assert_eq!(task["after"]["version"], "1.0.0");
    assert_eq!(task["after"]["ownership"], "managed");
    assert!(task.get("mapping").is_none(), "provider facts stay private");

    let (_, inv, _, _) = s.run(&["install", "inventory"], &[]);
    assert_eq!(inv["entries"][0]["package_id"], "helix");
    let (_, view, _, _) = s.run(&["install", "catalog", "helix"], &[]);
    assert_eq!(view["entries"][0]["actions"], serde_json::json!(["update", "uninstall"]));

    // Same key twice: one logical task.
    let p = plan(&s, "update", "helix");
    let (code, first, _, _) = s.run(&["install", "submit", "--plan", &p, "--key", "k-update", "--detach"], &[]);
    assert_eq!(code, 0);
    assert_eq!(first["status"], "created");
    let (code, again, _, _) = s.run(&["install", "submit", "--plan", &p, "--key", "k-update", "--detach"], &[]);
    assert_eq!(code, 0);
    assert_eq!(again["status"], "existing");
    assert_eq!(again["task_id"], first["task_id"]);
    let (code, list, _, _) = s.run(&["install", "run"], &[]);
    assert_eq!(code, 0);
    assert_eq!(list["tasks"].as_array().unwrap().len(), 2);
    let (code, _, text, _) = s.run(&["install", "tasks", "--format", "text"], &[]);
    assert_eq!(code, 0);
    assert!(text.contains("job_") && text.contains("succeeded"), "{text}");

    // The shorthand previews and runs after `--yes`; stdin is not a terminal.
    let (code, task, _, _) = s.run(&["install", "helix", "--op", "uninstall", "--yes"], &[]);
    assert_eq!(code, 0);
    assert_eq!(task["state"], "succeeded");
    let (_, inv, _, _) = s.run(&["install", "inventory"], &[]);
    assert!(inv["entries"].as_array().unwrap().iter().all(|e| e["package_id"] != "helix"));
    eprintln!("v07c {} ms", t.elapsed().as_millis());
}

#[test]
fn v04_two_processes_one_key_one_task() {
    let t = Instant::now();
    let s = sandbox();
    let p = plan(&s, "install", "helix");
    let args = |key: &'static str| {
        vec![
            "install".to_string(),
            "submit".to_string(),
            "--plan".to_string(),
            p.clone(),
            "--key".to_string(),
            key.to_string(),
            "--detach".to_string(),
        ]
    };
    let (oa, ob) = std::thread::scope(|scope| {
        let a = scope.spawn(|| s.spawn(&args("same"), &[]));
        let b = scope.spawn(|| s.spawn(&args("same"), &[]));
        (a.join().unwrap(), b.join().unwrap())
    });
    let statuses: Vec<String> = [oa, ob]
        .iter()
        .map(|o| {
            let v: Value = serde_json::from_str(String::from_utf8_lossy(&o.stdout).trim()).unwrap_or(Value::Null);
            v["status"].as_str().unwrap_or("none").to_string()
        })
        .collect();
    let mut sorted = statuses.clone();
    sorted.sort();
    assert_eq!(sorted, vec!["created".to_string(), "existing".to_string()], "{statuses:?}");
    let (_, list, _, _) = s.run(&["install", "tasks"], &[]);
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    eprintln!("v04p {} ms", t.elapsed().as_millis());
}

#[test]
fn v07_env_install_keeps_the_configuration_file_route() {
    let t = Instant::now();
    let s = sandbox();
    // A missing file fails inside the configuration installer before any
    // write; the application route is a different command.
    let (code, _, _, stderr) = s.run(&["env", "install", "does-not-exist.at"], &[]);
    assert_ne!(code, 0);
    assert!(!stderr.contains("unknown_id") && !stderr.contains("install/1"), "not handled by the application route: {stderr}");
    let (code, _, out, _) = s.run(&["install", "--help"], &[]);
    assert_eq!(code, 0);
    for word in ["catalog", "inventory", "plan", "submit", "task", "run"] {
        assert!(out.contains(word), "help lists {word}");
    }
    eprintln!("v07d {} ms", t.elapsed().as_millis());
}

/// A malformed request and an unusable state directory both answer with a
/// contract document; neither is a panic.
#[test]
fn v08_bad_arguments_and_unusable_state_dir_answer_in_contract() {
    let t = Instant::now();
    let s = sandbox();
    let (code, _, _, stderr) = s.run(&["install", "plan", "--op", "rm", "--id", "helix"], &[]);
    let err: Value = serde_json::from_str(stderr.trim()).unwrap_or_else(|e| panic!("stderr is not a document: {e}: {stderr}"));
    assert_eq!((code, err["error"]["code"].as_str()), (2, Some("invalid_argument")));

    let blocker = s.dir.join("blocker");
    std::fs::write(&blocker, b"").unwrap();
    let (code, _, _, stderr) = s.run(&["install", "tasks"], &[("AUTO_INSTALL_STATE_DIR", &blocker.join("state").display().to_string())]);
    let err: Value = serde_json::from_str(stderr.trim()).unwrap_or_else(|e| panic!("stderr is not a document: {e}: {stderr}"));
    assert_eq!((code, err["error"]["code"].as_str()), (1, Some("read_failed")));
    assert!(!stderr.contains("panicked"), "no panic: {stderr}");
    eprintln!("v08_contract_errors {} ms", t.elapsed().as_millis());
}

const AUTONIX_V1_CLI_CATALOG: &str = r#"{
  "schema_version": "autonix.software-catalog/v1",
  "image_role": "target",
  "read_only": true,
  "writable_install_supported": false,
  "required_capabilities": ["cli.vim-neovim"],
  "flake_lock_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "entries": [
    {
      "id": "neovim-vim",
      "title": "Neovim",
      "summary": "Preinstalled editor",
      "keywords": ["vim", "editor"],
      "category": "cli-base",
      "item_kind": "system-component",
      "provider": "nixpkgs",
      "image_role": "shared",
      "scope": "system",
      "support_status": "preinstalled",
      "capabilities": ["cli.vim-neovim"],
      "source": "nix-package-override",
      "nix_attr": "neovim",
      "platforms": {"linux-x86_64": {"provider": "nixpkgs", "attr": "neovim", "installable": false}},
      "version": "0.10.2",
      "store_path": "/nix/store/000-neovim-0.10.2",
      "present_in_image": true,
      "installed_state": "image-preinstalled",
      "installable_now": false
    },
    {
      "id": "dev-rust",
      "title": "Rust Suite",
      "summary": "Optional user catalog entry",
      "keywords": ["rust", "cargo"],
      "category": "install-optional",
      "item_kind": "environment",
      "provider": "nixpkgs",
      "image_role": "optional",
      "scope": "user",
      "support_status": "catalog-only-not-installable",
      "capabilities": [],
      "source": "catalog-only",
      "nix_attr": "rustup",
      "platforms": {"linux-x86_64": {"provider": "nixpkgs", "attr": "rustup", "installable": false}},
      "version": null,
      "store_path": null,
      "present_in_image": false,
      "installed_state": "not-installed-catalog-only",
      "installable_now": false
    }
  ]
}"#;

#[test]
fn v07_cli_consumes_autonix_v1_catalog_readonly_and_refuses_writes() {
    let t = Instant::now();
    let s = sandbox();
    std::fs::write(s.dir.join("catalog.json"), AUTONIX_V1_CLI_CATALOG).unwrap();

    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let (code, view, _, _) = s.run(&["install", "catalog", "editor"], &[]);
        assert_eq!(code, 0);
        assert!(
            view["catalog_revision"]
                .as_str()
                .is_some_and(|r| r.starts_with("autonix-v1-target-")),
            "{view}"
        );
        let err = s.error(&["install", "plan", "--op", "uninstall", "--id", "neovim-vim"], &[]);
        assert_eq!(err["error"]["code"], "not_managed");
        let err = s.error(&["install", "plan", "--op", "install", "--id", "dev-rust"], &[]);
        assert_eq!(err["error"]["code"], "unsupported_action");
    } else {
        // On non-Linux hosts (Windows), catalog listing still parses autonix.software-catalog/v1
        // cleanly without collapsing to empty, and platform mismatch refuses writes before provider.
        let (code, view, _, _) = s.run(&["install", "catalog", "rust"], &[]);
        assert_eq!(code, 0);
        assert!(
            view["catalog_revision"]
                .as_str()
                .is_some_and(|r| r.starts_with("autonix-v1-target-")),
            "{view}"
        );
        assert_eq!(view["entries"][0]["id"], "dev-rust");
        let err = s.error(&["install", "plan", "--op", "install", "--id", "dev-rust"], &[]);
        assert_eq!(err["error"]["code"], "platform_unsupported");
    }
    eprintln!("v07_autonix_v1 {} ms", t.elapsed().as_millis());
}
