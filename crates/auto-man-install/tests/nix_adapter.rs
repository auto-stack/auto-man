//! PLAN-006 T-03 logic: the Nix adapter's structured argv and read-back,
//! exercised against the scripted `fake-host` stand-in. This is not the
//! real-Nix gate (V-02); it checks argument shape, refusal paths and
//! reconciliation rules only.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use auto_man_install::catalog::Target;
use auto_man_install::contract::*;
use auto_man_install::provider::nix::{NixProvider, PROVIDER_ID};
use auto_man_install::provider::InstallProvider as _;
use auto_man_install::service::InstallService;

fn host_bin() -> PathBuf {
    std::env::var_os("AUTO_INSTALL_TEST_FAKE_HOST")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_fake-host")))
}
const CATALOG: &str = r#"{
  "schema": "auto-install-catalog/1",
  "revision": "r1",
  "items": [
    {"id": "helix", "title": "Helix", "summary": "", "keywords": [], "item_kind": "application", "mappings": [
      {"provider": "nix", "package_id": "helix", "source": "nixpkgs", "scope": "user",
       "platform": {"os": "linux", "arch": "x86_64"}, "support": {"install": true, "update": true, "uninstall": true}}]},
    {"id": "neovim", "title": "Neovim", "summary": "", "keywords": [], "item_kind": "application", "mappings": [
      {"provider": "nix", "package_id": "neovim", "scope": "system",
       "platform": {"os": "linux", "arch": "x86_64"}, "support": {"install": false, "update": false, "uninstall": false}}]}
  ]
}"#;

struct Setup {
    _dir: tempfile::TempDir,
    svc: InstallService,
    profile: PathBuf,
}

/// Two tests inject host faults through the process environment; one at a time.
static ENV: Mutex<()> = Mutex::new(());

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("catalog.json"), CATALOG).unwrap();
    std::fs::write(dir.path().join("system.json"), r#"[{"pname":"neovim","version":"0.10.8"}]"#).unwrap();
    let profile = dir.path().join("state").join("profile");
    let nix = NixProvider {
        nix: host_bin(),
        profile: profile.clone(),
        system_packages: Some(dir.path().join("system.json")),
    };
    let mut svc = InstallService::with_providers(
        dir.path().join("state"),
        dir.path().join("catalog.json"),
        vec![Box::new(nix)],
    )
    .unwrap();
    svc.target = Target::from_env("linux", "x86_64", Some("autonix"));
    svc.lock_timeout = std::time::Duration::from_secs(5);
    Setup { _dir: dir, svc, profile }
}

fn elements(profile: &PathBuf) -> serde_json::Value {
    let p = PathBuf::from(format!("{}.elements.json", profile.display()));
    serde_json::from_str(&std::fs::read_to_string(p).unwrap_or_else(|_| "[]".into())).unwrap()
}

fn op(svc: &InstallService, op: Op, id: &str) -> Result<Plan> {
    svc.plan(&PlanRequest { op, id: id.to_string(), scope: None })
}

#[test]
fn nix_lifecycle_install_update_uninstall_through_structured_argv() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let s = setup();
    // An absent profile is a genuine empty profile.
    assert!(s.svc.inventory().unwrap().entries.iter().all(|e| e.ownership == Ownership::System));

    let plan = op(&s.svc, Op::Install, "helix").unwrap();
    let r = s.svc.submit(&plan.plan_id, None, true).unwrap();
    assert_eq!(r.state, Some(TaskState::Succeeded));
    let el = elements(&s.profile);
    assert_eq!(el[0]["attrPath"], "nixpkgs#helix");
    let task = s.svc.task(&r.task_id).unwrap();
    assert_eq!(task.outcome.as_ref().unwrap().argv,
        vec!["profile".to_string(), "add".to_string(), "--profile".to_string(), s.profile.display().to_string(), "helix".to_string()]);
    assert_eq!(task.after.as_ref().unwrap().version.as_deref(), Some("1.0.0"));

    let plan = op(&s.svc, Op::Update, "helix").unwrap();
    let r = s.svc.submit(&plan.plan_id, None, true).unwrap();
    assert_eq!(s.svc.task(&r.task_id).unwrap().after.as_ref().unwrap().version.as_deref(), Some("2.0.0"));

    let plan = op(&s.svc, Op::Uninstall, "helix").unwrap();
    let r = s.svc.submit(&plan.plan_id, None, true).unwrap();
    let task = s.svc.task(&r.task_id).unwrap();
    assert_eq!(task.state, TaskState::Succeeded);
    // The removal targets exactly the literal store path the preview saw.
    assert_eq!(task.outcome.as_ref().unwrap().argv[4],
        "/nix/store/00000000000000000000000000000000-helix-2.0.0");
    assert_eq!(elements(&s.profile).as_array().unwrap().len(), 0);
    // System software is untouched and stays read-only.
    let inv = s.svc.inventory().unwrap();
    assert!(inv.entries.iter().any(|e| e.package.package_id == "neovim" && e.ownership == Ownership::System));
    assert!(inv.entries.iter().all(|e| e.package.provider == PROVIDER_ID));
    eprintln!("nix_lifecycle {} ms", t.elapsed().as_millis());
}

#[test]
fn nix_system_and_same_name_other_scope_are_not_writable() {
    let t = Instant::now();
    let s = setup();
    assert_eq!(op(&s.svc, Op::Uninstall, "neovim").unwrap_err().code, Code::NotManaged);
    assert_eq!(op(&s.svc, Op::Install, "neovim").unwrap_err().code, Code::NotManaged);
    // No user-profile write happened: the profile file was never created.
    assert!(!s.profile.exists());
    eprintln!("nix_system {} ms", t.elapsed().as_millis());
}

#[test]
fn nix_unreadable_listing_is_a_read_failure_not_an_empty_profile() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let s = setup();
    let plan = op(&s.svc, Op::Install, "helix").unwrap();
    s.svc.submit(&plan.plan_id, None, true).unwrap();
    assert!(s.profile.exists());
    std::env::set_var("FAKE_HOST_GARBAGE", "1");
    let inventory = s.svc.inventory().unwrap_err();
    let refused = op(&s.svc, Op::Uninstall, "helix").unwrap_err();
    std::env::remove_var("FAKE_HOST_GARBAGE");
    assert_eq!(inventory.code, Code::ReadFailed);
    assert_eq!(refused.code, Code::ReadFailed, "an unreadable profile never reads as empty");
    // Once readable again the same request is a normal preview.
    assert!(op(&s.svc, Op::Uninstall, "helix").is_ok());
    eprintln!("nix_unreadable {} ms", t.elapsed().as_millis());
}

/// The host manager committed but the worker died before logging: the next
/// worker settles the task from the real profile, replaying nothing.
#[test]
fn nix_committed_write_is_recovered_from_actual_state() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let s = setup();
    let plan = op(&s.svc, Op::Install, "helix").unwrap();
    std::env::set_var("FAKE_HOST_COMMIT_THEN_FAIL", "1");
    let r = s.svc.submit(&plan.plan_id, None, true).unwrap();
    std::env::remove_var("FAKE_HOST_COMMIT_THEN_FAIL");
    let task = s.svc.task(&r.task_id).unwrap();
    // The process reported failure: not a success, but the change is on disk.
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(elements(&s.profile)[0]["attrPath"], "nixpkgs#helix");

    // The worker stops mid-flight next time; a later worker reconciles.
    use auto_man_install::store::StoreFile;
    {
        let _l = s.svc.store.lock().unwrap();
        let mut f: StoreFile = s.svc.store.load().unwrap();
        f.tasks[0].task.state = TaskState::Running;
        f.tasks[0].task.failure = None;
        f.tasks[0].task.outcome = None;
        s.svc.store.save(&f).unwrap();
    }
    let list = s.svc.drive().unwrap();
    assert_eq!(list.tasks[0].state, TaskState::Succeeded);
    assert!(list.tasks[0].recovered);
    eprintln!("nix_recover {} ms", t.elapsed().as_millis());
}

#[test]
fn nix_unavailable_binary_disables_writes_with_a_reason() {
    let t = Instant::now();
    let mut s = setup();
    let missing = NixProvider {
        nix: PathBuf::from("definitely-not-a-nix-binary"),
        profile: s.profile.clone(),
        system_packages: None,
    };
    assert_eq!(missing.availability().unwrap_err().code, Code::ProviderUnavailable);
    s.svc.providers = vec![Box::new(missing)];
    let view = s.svc.catalog_view("").unwrap();
    assert!(view.entries.iter().all(|e| e.availability == Availability::Unsupported && e.actions.is_empty()));
    assert!(view.entries.iter().any(|e| e.reason == Some(Code::ProviderUnavailable)));
    assert_eq!(op(&s.svc, Op::Install, "helix").unwrap_err().code, Code::ProviderUnavailable);
    eprintln!("nix_unavailable {} ms", t.elapsed().as_millis());
}

#[test]
fn nix_parses_profile_v3_element_map_json() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let s = setup();
    let plan = op(&s.svc, Op::Install, "helix").unwrap();
    s.svc.submit(&plan.plan_id, None, true).unwrap();

    std::env::set_var("FAKE_HOST_V3", "1");
    let inv_res = s.svc.inventory();
    std::env::remove_var("FAKE_HOST_V3");
    let inv = inv_res.expect("v3 element map must read back");
    assert!(
        inv.entries
            .iter()
            .any(|e| e.package.package_id == "helix" && e.ownership == Ownership::Managed),
        "v3 inventory missing managed helix: {inv:?}"
    );

    // Full update + uninstall lifecycle under v3 map JSON (element name on upgrade,
    // literal unescaped store path on remove).
    std::env::set_var("FAKE_HOST_V3", "1");
    let up = op(&s.svc, Op::Update, "helix").unwrap();
    let up_r = s.svc.submit(&up.plan_id, None, true).unwrap();
    assert_eq!(up_r.state, Some(TaskState::Succeeded));
    let up_task = s.svc.task(&up_r.task_id).unwrap();
    assert_eq!(up_task.outcome.as_ref().unwrap().argv[4], "helix");
    assert_eq!(up_task.after.as_ref().unwrap().version.as_deref(), Some("2.0.0"));

    let rm = op(&s.svc, Op::Uninstall, "helix").unwrap();
    let rm_r = s.svc.submit(&rm.plan_id, None, true).unwrap();
    std::env::remove_var("FAKE_HOST_V3");
    assert_eq!(rm_r.state, Some(TaskState::Succeeded));
    assert!(s.svc.inventory().unwrap().entries.iter().all(|e| e.package.package_id != "helix"));
    eprintln!("nix_v3_map {} ms", t.elapsed().as_millis());
}

#[test]
fn nix_interrupted_update_requires_more_than_an_installed_package() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let s = setup();
    let install = op(&s.svc, Op::Install, "helix").unwrap();
    s.svc.submit(&install.plan_id, None, true).unwrap();
    let update = op(&s.svc, Op::Update, "helix").unwrap();
    let receipt = s.svc.submit(&update.plan_id, None, false).unwrap();
    let mut file = s.svc.store.load().unwrap();
    let before = file.tasks[0].task.after.clone();
    let task = &mut file.tasks[1].task;
    task.state = TaskState::Running;
    task.before = before;
    s.svc.store.save(&file).unwrap();
    s.svc.drive().unwrap();
    let task = s.svc.task(&receipt.task_id).unwrap();
    assert_eq!(task.state, TaskState::Interrupted);
    assert!(task.recovered);
    assert_eq!(task.after, task.before);
    // A different source can provide the same attribute with a new version.
    // Nix never resolved a pinned upgrade version for this request.
    let mut file = s.svc.store.load().unwrap();
    let task = &mut file.tasks[1].task;
    task.state = TaskState::Running;
    task.recovered = false;
    task.failure = None;
    let mut replacement = elements(&s.profile);
    replacement[0]["originalUrl"] = serde_json::json!("other-source");
    replacement[0]["storePaths"] = serde_json::json!(["/nix/store/other-helix-9"]);
    std::fs::write(
        format!("{}.elements.json", s.profile.display()),
        serde_json::to_vec(&replacement).unwrap(),
    ).unwrap();
    s.svc.store.save(&file).unwrap();
    s.svc.drive().unwrap();
    let task = s.svc.task(&receipt.task_id).unwrap();
    assert_eq!(task.after.unwrap().version.as_deref(), Some("9"));
    assert_eq!(task.state, TaskState::Interrupted);
    eprintln!("nix update recovery {:?}", t.elapsed());
}

#[test]
fn nix_queue_is_bound_to_the_original_empty_profile() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let s = setup();
    let plan = op(&s.svc, Op::Install, "helix").unwrap();
    let id = s.svc.submit(&plan.plan_id, None, false).unwrap().task_id;
    let other = s.profile.with_file_name("other");
    let mut changed = InstallService::with_providers(
        s._dir.path().join("state"),
        s._dir.path().join("catalog.json"),
        vec![Box::new(NixProvider {
            nix: host_bin(),
            profile: other.clone(),
            system_packages: None,
        })],
    ).unwrap();
    changed.target = Target::from_env("linux", "x86_64", Some("autonix"));
    changed.drive().unwrap();
    let task = changed.task(&id).unwrap();
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.failure.unwrap().code, Code::StateChanged);
    assert!(!other.exists() && !s.profile.exists());
    assert_eq!(elements(&other), serde_json::json!([]));

    // Reopen a real persisted resolution against B after staging an
    // interrupted removal from A. Absence on B proves nothing about A.
    let install = op(&s.svc, Op::Install, "helix").unwrap();
    s.svc.submit(&install.plan_id, None, true).unwrap();
    let remove = op(&s.svc, Op::Uninstall, "helix").unwrap();
    let id = s.svc.submit(&remove.plan_id, None, false).unwrap().task_id;
    let mut records = s.svc.store.load().unwrap();
    records.tasks.last_mut().unwrap().task.state = TaskState::Running;
    s.svc.store.save(&records).unwrap();
    changed.drive().unwrap();
    let recovered = changed.task(&id).unwrap();
    assert_eq!(recovered.state, TaskState::Interrupted);
    assert_eq!(recovered.failure.unwrap().code, Code::Interrupted);
    assert_eq!(elements(&s.profile).as_array().unwrap().len(), 1);
    assert!(!other.exists());
    eprintln!("nix changed profile {:?}", t.elapsed());
}
