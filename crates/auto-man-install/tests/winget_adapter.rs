//! PLAN-008 T-02 logic: the WinGet adapter's identity and read-back rules,
//! exercised against the scripted `fake-host winget` stand-in and a JSON
//! uninstall registry. The real Windows lifecycle (V-01) is a separate job.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use auto_man_install::catalog::Target;
use auto_man_install::contract::*;
use auto_man_install::provider::winget::{ArpSource, WingetProvider};
use auto_man_install::service::InstallService;

const HOST: &str = env!("CARGO_BIN_EXE_fake-host");

/// The adapter mutates process environment for fault injection; tests in one
/// binary share the process under `cargo test`.
static ENV: Mutex<()> = Mutex::new(());

const CATALOG: &str = r#"{
  "schema": "auto-install-catalog/1",
  "revision": "w1",
  "items": [
    {"id": "jq", "title": "jq", "summary": "JSON processor", "keywords": [], "item_kind": "application",
     "mappings": [{"provider": "winget", "package_id": "jqlang.jq", "source": "winget", "scope": "user",
       "support": {"install": true, "update": true, "uninstall": true}}]},
    {"id": "pinned", "title": "Pinned", "summary": "", "keywords": [], "item_kind": "application",
     "mappings": [{"provider": "winget", "package_id": "Example.Pinned", "scope": "user", "version": "1.0.0",
       "support": {"install": true, "update": true, "uninstall": true}}]}
  ]
}"#;

struct Setup {
    _dir: tempfile::TempDir,
    svc: InstallService,
}

impl Drop for Setup {
    fn drop(&mut self) {
        clear_env();
    }
}

fn clear_env() {
    for k in ["FAKE_HOST_AS", "FAKE_WINGET_FAIL", "FAKE_WINGET_LIST_EXIT", "FAKE_WINGET_NO_KEY", "FAKE_WINGET_TWO_KEYS"] {
        std::env::remove_var(k);
    }
}

fn setup(extra: &[(&str, &str)]) -> Setup {
    clear_env();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("catalog.json"), CATALOG).unwrap();
    let arp_file = dir.path().join("arp.json");
    std::fs::write(&arp_file, r#"{"user":{},"machine":{}}"#).unwrap();
    std::env::set_var("FAKE_WINGET_ARP", &arp_file);
    std::env::set_var("FAKE_HOST_AS", "winget");
    std::env::set_var("FAKE_WINGET_VERSIONS", r#"{"jqlang.jq":["2.0.0","1.0.0"],"Example.Pinned":["3.0.0","2.0.0","1.0.0"]}"#);
    std::env::set_var("FAKE_WINGET_LISTED", "");
    for (k, v) in extra {
        std::env::set_var(k, v);
    }
    let provider = WingetProvider {
        winget: PathBuf::from(HOST),
        arp: ArpSource::File(arp_file),
        receipts: None,
    };
    let mut svc = InstallService::with_providers(
        dir.path().join("state"),
        dir.path().join("catalog.json"),
        vec![Box::new(provider)],
    )
    .unwrap();
    svc.target = Target::from_env("windows", "x86_64", None);
    svc.lock_timeout = Duration::from_secs(5);
    // The scripted host answers `list` from the same registry file.
    std::env::set_var("FAKE_WINGET_LISTED", "");
    Setup { _dir: dir, svc }
}

fn plan(svc: &InstallService, op: Op, id: &str) -> Result<Plan> {
    svc.plan(&PlanRequest { op, id: id.to_string(), scope: None })
}

fn run(svc: &InstallService, op: Op, id: &str) -> Result<Task> {
    let p = plan(svc, op, id)?;
    let receipt = svc.submit(&p.plan_id, None, true)?;
    svc.task(&receipt.task_id)
}

#[test]
fn winget_lifecycle_install_update_uninstall_with_receipt_identity() {
    let _guard = ENV.lock().unwrap();
    let t = Instant::now();
    let s = setup(&[]);
    assert!(s.svc.inventory().unwrap().entries.is_empty(), "nothing installed, nothing listed");

    let task = run(&s.svc, Op::Install, "jq").unwrap();
    assert_eq!(task.state, TaskState::Succeeded, "{:?}", task.failure);
    // Newest offered version first.
    assert_eq!(task.outcome.as_ref().unwrap().argv.iter().position(|a| a == "2.0.0").is_some(), true);
    assert!(task.outcome.as_ref().unwrap().argv.contains(&"--scope".to_string()));
    assert!(task.outcome.as_ref().unwrap().argv.contains(&"user".to_string()));
    assert_eq!(task.after.as_ref().unwrap().version.as_deref(), Some("2.0.0"));
    // The task document and the catalog must not disagree about who owns it.
    assert_eq!(task.after.as_ref().unwrap().ownership, Ownership::Managed, "the task's own success is the record");

    // Only now is the item writable, with its version read from the registry.
    let view = s.svc.catalog_view("jq").unwrap();
    assert_eq!(view.entries[0].actions, vec![Op::Update, Op::Uninstall]);
    assert_eq!(view.entries[0].installed.as_ref().unwrap().version.as_deref(), Some("2.0.0"));

    // The source offers nothing newer.
    assert_eq!(plan(&s.svc, Op::Update, "jq").unwrap_err().code, Code::UnsupportedAction);

    // A pinned install keeps its version; an update goes to the newest.
    let task = run(&s.svc, Op::Install, "pinned").unwrap();
    assert_eq!(task.state, TaskState::Succeeded, "{:?}", task.failure);
    assert_eq!(task.after.as_ref().unwrap().version.as_deref(), Some("1.0.0"));
    let task = run(&s.svc, Op::Update, "pinned").unwrap();
    assert_eq!(task.state, TaskState::Succeeded, "{:?}", task.failure);
    assert_eq!(task.after.as_ref().unwrap().version.as_deref(), Some("3.0.0"));
    assert_eq!(task.after.as_ref().unwrap().ownership, Ownership::Managed);

    let task = run(&s.svc, Op::Uninstall, "jq").unwrap();
    assert_eq!(task.state, TaskState::Succeeded, "{:?}", task.failure);
    let view = s.svc.catalog_view("jq").unwrap();
    assert!(view.entries[0].installed.is_none());
    assert_eq!(view.entries[0].actions, vec![Op::Install]);
    eprintln!("winget_lifecycle {} ms", t.elapsed().as_millis());
}

#[test]
fn winget_external_installs_are_read_only() {
    let _guard = ENV.lock().unwrap();
    let t = Instant::now();
    let s = setup(&[]);
    std::env::set_var("FAKE_WINGET_LISTED", "jqlang.jq");
    let view = s.svc.catalog_view("").unwrap();
    let jq = view.entries.iter().find(|e| e.id == "jq").unwrap();
    assert!(jq.installed.as_ref().is_some_and(|i| i.ownership == Ownership::External));
    assert!(jq.actions.is_empty());
    assert_eq!(jq.reason, Some(Code::NotManaged));
    assert_eq!(plan(&s.svc, Op::Uninstall, "jq").unwrap_err().code, Code::NotManaged);
    assert_eq!(plan(&s.svc, Op::Update, "jq").unwrap_err().code, Code::NotManaged);
    assert_eq!(plan(&s.svc, Op::Install, "jq").unwrap_err().code, Code::UnsupportedAction);
    // Nothing was written: no receipt, no registry key.
    assert!(s.svc.inventory().unwrap().entries.is_empty());
    eprintln!("winget_external {} ms", t.elapsed().as_millis());
}

#[test]
fn winget_unverifiable_or_ambiguous_identity_is_not_success() {
    let _guard = ENV.lock().unwrap();
    let t = Instant::now();
    let s = setup(&[("FAKE_WINGET_NO_KEY", "1")]);
    let task = run(&s.svc, Op::Install, "jq").unwrap();
    assert_eq!(task.state, TaskState::Failed, "an install that registered nothing is not verified");
    assert_eq!(task.outcome.as_ref().unwrap().exit_code, Some(0), "the host reported success; the read-back did not");

    let s = setup(&[("FAKE_WINGET_TWO_KEYS", "1")]);
    let task = run(&s.svc, Op::Install, "jq").unwrap();
    assert_eq!(task.state, TaskState::Failed, "two keys appeared: ownership cannot be proven");
    assert!(!s.svc.store.dir.join("winget-receipts.json").exists(), "no receipt was written");
    eprintln!("winget_identity {} ms", t.elapsed().as_millis());
}

#[test]
fn winget_host_failures_are_reported_not_guessed() {
    let _guard = ENV.lock().unwrap();
    let t = Instant::now();
    let s = setup(&[("FAKE_WINGET_FAIL", "1")]);
    let task = run(&s.svc, Op::Install, "jq").unwrap();
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.outcome.as_ref().unwrap().exit_code, Some(19));

    // `list` failing with anything but "no match" is a read failure.
    let s = setup(&[("FAKE_WINGET_LIST_EXIT", "5")]);
    assert_eq!(s.svc.catalog_view("").unwrap_err().code, Code::ReadFailed, "a failed read is not an empty catalog");
    assert_eq!(plan(&s.svc, Op::Install, "jq").unwrap_err().code, Code::ReadFailed);
    eprintln!("winget_failures {} ms", t.elapsed().as_millis());
}

#[cfg(windows)]
#[test]
fn winget_real_registry_is_readable_on_this_machine() {
    let t = Instant::now();
    let arp = auto_man_install::provider::winget::read_registry().unwrap();
    assert!(!arp.machine.is_empty(), "a Windows machine has machine-scope uninstall entries");
    assert!(arp.machine.values().all(|e| !e.display_name.is_empty()));
    eprintln!("winget_real_registry user={} machine={} {} ms", arp.user.len(), arp.machine.len(), t.elapsed().as_millis());
}
