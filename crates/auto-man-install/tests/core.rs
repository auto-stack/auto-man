//! PLAN-006 T-02/T-04 core behaviour with an in-process fake provider:
//! catalog/state separation, unknown-input rejection, stale previews,
//! idempotency, locking, failure and recovery from actual state.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use auto_man_install::contract::*;
use auto_man_install::provider::{InstallProvider, Observation, Resolution};
use auto_man_install::service::InstallService;

#[derive(Default)]
struct Fake {
    /// package_id -> (version, ownership); only user-scope entries.
    installed: BTreeMap<String, (String, Ownership)>,
    calls: Vec<String>,
    unreadable: bool,
    available: bool,
    next_exit: i32,
    /// Apply the change when the exit code is 0.
    apply: bool,
    interrupt: Option<bool>,
    block_save: Option<std::path::PathBuf>,
}

struct FakeProvider(Arc<Mutex<Fake>>);

impl FakeProvider {
    fn new() -> Arc<Mutex<Fake>> {
        let state = Arc::new(Mutex::new(Fake { available: true, next_exit: 0, apply: true, ..Default::default() }));
        state
    }
}

fn entry(package_id: &str, version: &str, ownership: Ownership) -> InstalledEntry {
    InstalledEntry {
        package: ProviderRef {
            provider: "nix".to_string(),
            package_id: package_id.to_string(),
            source: Some("nixpkgs".to_string()),
            scope: match ownership {
                Ownership::System => Scope::System,
                _ => Scope::User,
            },
        },
        catalog_id: None,
        version: Some(version.to_string()),
        previous_version: None,
        display_name: None,
        install_path: None,
        ownership,
        actions: match ownership {
            Ownership::Managed => vec![Op::Update, Op::Uninstall],
            _ => Vec::new(),
        },
    }
}

impl InstallProvider for FakeProvider {
    fn id(&self) -> &'static str {
        "nix"
    }

    fn availability(&self) -> Result<()> {
        if self.0.lock().unwrap().available {
            Ok(())
        } else {
            Err(InstallError::new(Code::ProviderUnavailable, "fake provider is off"))
        }
    }

    fn inventory(&self) -> Result<Vec<InstalledEntry>> {
        let mut s = self.0.lock().unwrap();
        s.calls.push("inventory".to_string());
        if s.unreadable {
            return Err(InstallError::new(Code::ReadFailed, "fake host manager cannot be read"));
        }
        Ok(s.installed.iter().map(|(id, (v, o))| entry(id, v, *o)).collect())
    }

    fn observe(&self, mapping: &Mapping) -> Result<Observation> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(format!("observe:{}", mapping.package_id));
        if s.unreadable {
            return Err(InstallError::new(Code::ReadFailed, "fake host manager cannot be read"));
        }
        let fingerprint: Vec<String> =
            s.installed.iter().map(|(id, (v, _))| format!("{id}={v}")).collect();
        Ok(Observation {
            state_token: fingerprint.join(","),
            installed: s.installed.get(&mapping.package_id).map(|(v, o)| entry(&mapping.package_id, v, *o)),
        })
    }

    fn resolve(&self, op: Op, mapping: &Mapping, _observed: &Observation) -> Result<Resolution> {
        self.0.lock().unwrap().calls.push(format!("resolve:{}:{}", op.as_str(), mapping.package_id));
        Ok(Resolution {
            target_version: Some("2.0.0".to_string()),
            estimated_download_bytes: Some(4096),
            requires_elevation: false,
            install_path: None,
            detail: Value::Null,
        })
    }

    fn execute(&self, task: &Task, _resolution: &Resolution) -> Result<ProcessOutcome> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(format!("execute:{}:{}", task.op.as_str(), task.target.package_id));
        if s.interrupt == Some(false) {
            drop(s);
            panic!("interruption before external write");
        }
        let exit = s.next_exit;
        if exit == 0 && s.apply {
            match task.op {
                Op::Install => {
                    s.installed.insert(task.target.package_id.clone(), ("1.0.0".to_string(), Ownership::Managed));
                }
                Op::Update => {
                    if let Some(slot) = s.installed.get_mut(&task.target.package_id) {
                        slot.0 = "2.0.0".to_string();
                    }
                }
                Op::Uninstall => {
                    s.installed.remove(&task.target.package_id);
                }
            }
        }
        if s.interrupt == Some(true) {
            drop(s);
            panic!("interruption after external write");
        }
        if let Some(path) = s.block_save.take() {
            std::fs::create_dir(path).unwrap();
        }
        Ok(ProcessOutcome {
            program: "fake-host".to_string(),
            argv: vec![task.op.as_str().to_string(), task.target.package_id.clone()],
            exit_code: Some(exit),
            stdout_tail: None,
            stderr_tail: None,
        })
    }

    fn desired_met(&self, task: &Task, observed: &Observation) -> bool {
        match task.op {
            Op::Uninstall => observed.installed.is_none(),
            Op::Install => observed.installed.is_some(),
            Op::Update => observed.installed.as_ref().and_then(|i| i.version.as_deref()) == Some("2.0.0"),
        }
    }
}

const CATALOG: &str = r#"{
  "schema": "auto-install-catalog/1",
  "revision": "r1",
  "items": [
    {"id": "helix", "title": "Helix", "summary": "终端编辑器", "keywords": ["editor", "编辑器"],
     "item_kind": "application", "mappings": [
       {"provider": "nix", "package_id": "helix", "source": "nixpkgs", "scope": "user",
        "platform": {"os": "linux", "arch": "x86_64"},
        "support": {"install": true, "update": true, "uninstall": true}}]},
    {"id": "neovim", "title": "Neovim", "summary": "", "keywords": [], "item_kind": "application",
     "mappings": [
       {"provider": "nix", "package_id": "neovim", "scope": "system",
        "platform": {"os": "linux", "arch": "x86_64"}, "support": {"install": false, "update": false, "uninstall": false}}]},
    {"id": "rust", "title": "Rust 开发", "summary": "", "keywords": [], "item_kind": "environment",
     "mappings": [
       {"provider": "nix", "package_id": "rustup", "scope": "user",
        "platform": {"os": "linux", "arch": "x86_64"}, "support": {"install": false, "update": false, "uninstall": false}}]},
    {"id": "winget-only", "title": "Only On Windows", "summary": "", "keywords": [], "item_kind": "application",
     "mappings": [
       {"provider": "winget", "package_id": "Foo.Foo", "scope": "user",
        "platform": {"os": "windows", "arch": "x86_64"}, "support": {"install": true, "update": true, "uninstall": true}}]},
    {"id": "ghost", "title": "No Adapter", "summary": "", "keywords": [], "item_kind": "application",
     "mappings": [
       {"provider": "apt", "package_id": "helix", "scope": "user",
        "platform": {"os": "linux", "arch": "x86_64"}, "support": {"install": true, "update": true, "uninstall": true}}]}
  ]
}"#;

struct Fixture {
    _dir: tempfile::TempDir,
    svc: InstallService,
    fake: Arc<Mutex<Fake>>,
}

fn fixture(catalog: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let catalog_path = dir.path().join("catalog.json");
    std::fs::write(&catalog_path, catalog).unwrap();
    let fake = FakeProvider::new();
    let svc = InstallService::with_providers(dir.path().join("state"), catalog_path, vec![Box::new(FakeProvider(fake.clone()))]).unwrap();
    Fixture { _dir: dir, svc, fake }
}

fn linux(svc: &mut InstallService) {
    svc.target = auto_man_install::catalog::Target::from_env("linux", "x86_64", Some("autonix"));
}

fn install(svc: &InstallService, id: &str) -> Result<Plan> {
    svc.plan(&PlanRequest { op: Op::Install, id: id.to_string(), scope: None })
}

fn submit(svc: &InstallService, plan: &Plan, key: Option<&str>) -> Result<SubmitReceipt> {
    svc.submit(&plan.plan_id, key, true)
}

fn entry_of<'a>(view: &'a CatalogView, id: &str) -> &'a CatalogEntry {
    view.entries.iter().find(|e| e.id == id).expect("entry present")
}

#[test]
fn v01_catalog_state_and_capabilities_are_separate() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    f.fake.lock().unwrap().installed.insert("neovim".to_string(), ("0.10.8".to_string(), Ownership::System));

    let view = f.svc.catalog_view("").unwrap();
    assert_eq!(view.schema_version, SCHEMA_VERSION);
    assert_eq!(view.interface.name(), INTERFACE);
    let helix = entry_of(&view, "helix");
    assert_eq!(helix.availability, Availability::Supported);
    assert_eq!(helix.actions, vec![Op::Install]);
    assert!(helix.installed.is_none(), "a supported catalog item is not `installed`");
    let neovim = entry_of(&view, "neovim");
    assert!(neovim.installed.as_ref().is_some_and(|i| i.ownership == Ownership::System));
    assert_eq!(neovim.reason, Some(Code::NotManaged));
    assert!(neovim.actions.is_empty(), "system software is read-only");
    assert_eq!(entry_of(&view, "rust").reason, Some(Code::UnsupportedAction));
    assert_eq!(entry_of(&view, "winget-only").reason, Some(Code::PlatformUnsupported));
    assert_eq!(entry_of(&view, "ghost").reason, Some(Code::ProviderMismatch));

    // Search by name and by Chinese keyword; "install" is just a word.
    let q = f.svc.catalog_view("编辑器").unwrap();
    assert_eq!(q.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["helix"]);
    assert!(f.svc.catalog_view("helix install").unwrap().entries.is_empty());
    eprintln!("v01 {} ms", t.elapsed().as_millis());
}

#[test]
fn v01_unknown_and_invalid_input_is_rejected_before_any_provider_call() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    let e = install(&f.svc, "nope; rm -rf /").unwrap_err();
    assert_eq!(e.code, Code::UnknownId);
    assert!(f.fake.lock().unwrap().calls.is_empty(), "unknown id must not reach the provider");

    let mut bad = fixture("{ not json");
    linux(&mut bad.svc);
    assert_eq!(bad.svc.catalog_view("").unwrap_err().code, Code::InvalidSchema);
    assert_eq!(install(&bad.svc, "helix").unwrap_err().code, Code::InvalidSchema);
    assert!(bad.fake.lock().unwrap().calls.is_empty());

    let mut wrong = fixture(r#"{"schema":"auto-install-catalog/2","revision":"r","items":[]}"#);
    linux(&mut wrong.svc);
    assert_eq!(wrong.svc.catalog_view("").unwrap_err().code, Code::InvalidSchema);

    let mut dup = fixture(&CATALOG.replace("\"id\": \"ghost\"", "\"id\": \"helix\""));
    linux(&mut dup.svc);
    assert_eq!(dup.svc.catalog_view("").unwrap_err().code, Code::InvalidSchema);

    let e = f.svc.plan(&PlanRequest { op: Op::Install, id: "helix".to_string(), scope: Some(Scope::System) }).unwrap_err();
    assert_eq!(e.code, Code::UnsupportedScope);
    let e = f.svc.plan(&PlanRequest { op: Op::Uninstall, id: "neovim".to_string(), scope: None }).unwrap_err();
    assert_eq!(e.code, Code::NotManaged);
    assert!(f.fake.lock().unwrap().calls.is_empty(), "nothing reached the provider");
    eprintln!("v01b {} ms", t.elapsed().as_millis());
}

#[test]
fn v01_failed_read_is_an_error_not_an_empty_list() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    f.fake.lock().unwrap().unreadable = true;
    assert_eq!(f.svc.inventory().unwrap_err().code, Code::ReadFailed);
    assert_eq!(f.svc.catalog_view("").unwrap_err().code, Code::ReadFailed);
    assert_eq!(install(&f.svc, "helix").unwrap_err().code, Code::ReadFailed);
    assert!(std::fs::read_dir(f.svc.store.dir.join("plans")).unwrap().next().is_none(), "no preview was written");
    eprintln!("v01c {} ms", t.elapsed().as_millis());
}

#[test]
fn v07_plan_submit_task_roundtrip_and_idempotency() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    let plan = install(&f.svc, "helix").unwrap();
    assert_eq!(plan.op, Op::Install);
    assert_eq!(plan.target.package_id, "helix");
    assert_eq!(plan.target.provider, "nix");
    assert_eq!(plan.target.scope, Scope::User);
    assert!(!plan.requires_elevation);
    assert!(!plan.state_token.contains("nix/store"), "product state stays opaque");
    let public = serde_json::to_value(&plan).unwrap();
    assert!(public.get("mapping").is_none() && public.get("resolution").is_none(), "provider facts are private");
    assert_eq!(public["interface"], INTERFACE);

    let receipt = submit(&f.svc, &plan, Some("k1")).unwrap();
    assert_eq!(receipt.status, SubmitStatus::Created);
    assert_eq!(receipt.state, Some(TaskState::Succeeded));
    let task = f.svc.task(&receipt.task_id).unwrap();
    assert_eq!(task.state, TaskState::Succeeded);
    assert!(task.before.is_none());
    assert_eq!(task.after.as_ref().unwrap().version.as_deref(), Some("1.0.0"));
    assert_eq!(task.outcome.as_ref().unwrap().exit_code, Some(0));
    assert!(!task.recovered);
    let states: Vec<TaskState> = task.events.iter().map(|e| e.state).collect();
    assert_eq!(states, vec![TaskState::Queued, TaskState::Preparing, TaskState::Running, TaskState::Reconciling, TaskState::Succeeded]);

    // Same key, same plan: one logical task, nothing re-run.
    let again = f.svc.submit(&plan.plan_id, Some("k1"), true).unwrap();
    assert_eq!(again.status, SubmitStatus::Existing);
    assert_eq!(again.task_id, receipt.task_id);
    assert_eq!(f.svc.tasks().unwrap().tasks.len(), 1);
    assert_eq!(f.fake.lock().unwrap().calls.iter().filter(|c| c.starts_with("execute")).count(), 1);

    // Same key, a different plan: refused.
    let update = f.svc.plan(&PlanRequest { op: Op::Update, id: "helix".to_string(), scope: None }).unwrap();
    assert_eq!(update.current_version.as_deref(), Some("1.0.0"));
    assert_eq!(update.target_version.as_deref(), Some("2.0.0"));
    assert_eq!(submit(&f.svc, &update, Some("k1")).unwrap_err().code, Code::IdempotencyConflict);

    // A consumed plan cannot be submitted twice without a key.
    assert_eq!(submit(&f.svc, &plan, None).unwrap_err().code, Code::PlanUnknown);
    assert_eq!(f.svc.submit("does-not-exist", None, false).unwrap_err().code, Code::PlanUnknown);
    eprintln!("v07 {} ms", t.elapsed().as_millis());
}

#[test]
fn v04_stale_plan_is_state_changed_and_writes_nothing() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    let plan = install(&f.svc, "helix").unwrap();
    // Someone else installs the same package after the preview.
    f.fake.lock().unwrap().installed.insert("helix".to_string(), ("9.9.9".to_string(), Ownership::External));
    let e = submit(&f.svc, &plan, None).unwrap_err();
    assert_eq!(e.code, Code::StateChanged);
    assert!(f.fake.lock().unwrap().calls.iter().all(|c| !c.starts_with("execute")));
    assert!(f.svc.tasks().unwrap().tasks.is_empty());
    assert_eq!(f.svc.submit(&plan.plan_id, None, false).unwrap_err().code, Code::PlanUnknown, "a stale preview is consumed");

    // External software is never uninstalled or updated through this core.
    let e = f.svc.plan(&PlanRequest { op: Op::Uninstall, id: "helix".to_string(), scope: None }).unwrap_err();
    assert_eq!(e.code, Code::NotManaged);
    assert!(f.fake.lock().unwrap().installed.contains_key("helix"), "the external entry is untouched");
    eprintln!("v04 {} ms", t.elapsed().as_millis());
}

#[test]
fn v04_expired_preview_is_refused() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    f.svc.plan_ttl_ms = 1;
    let plan = install(&f.svc, "helix").unwrap();
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(submit(&f.svc, &plan, None).unwrap_err().code, Code::PlanExpired);
    assert!(f.fake.lock().unwrap().calls.iter().all(|c| !c.starts_with("execute")));
    eprintln!("v04b {} ms", t.elapsed().as_millis());
}

#[test]
fn v05_provider_failure_is_not_reported_as_success() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    let plan = install(&f.svc, "helix").unwrap();
    {
        let mut s = f.fake.lock().unwrap();
        s.next_exit = 3;
        s.apply = false;
    }
    let receipt = submit(&f.svc, &plan, None).unwrap();
    let task = f.svc.task(&receipt.task_id).unwrap();
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.outcome.as_ref().unwrap().exit_code, Some(3));
    assert_eq!(task.failure.as_ref().unwrap().code, Code::ProviderFailed);
    assert!(task.failure.as_ref().unwrap().retryable);
    assert!(task.after.is_none());

    // Exit 0 but the read-back disagrees: still not a success.
    let plan = install(&f.svc, "helix").unwrap();
    f.fake.lock().unwrap().next_exit = 0;
    let receipt = submit(&f.svc, &plan, None).unwrap();
    assert_eq!(f.svc.task(&receipt.task_id).unwrap().state, TaskState::Failed);
    assert!(f.fake.lock().unwrap().calls.iter().any(|c| c == "observe:helix"), "the result was read back");

    // Retry goes through a fresh preview of the same intent.
    let retry = f.svc.retry_request(&receipt.task_id).unwrap();
    assert_eq!((retry.op, retry.id.as_str()), (Op::Install, "helix"));
    eprintln!("v05 {} ms", t.elapsed().as_millis());
}

/// Put a task into the store as a worker that died mid-flight would leave it.
fn seed_in_flight(f: &Fixture, op: Op, package_id: &str, state: TaskState) -> String {
    use auto_man_install::store::{StoreFile, TaskRecord};
    let _lock = f.svc.store.lock().unwrap();
    let mut file: StoreFile = f.svc.store.load().unwrap();
    let now = auto_man_install::util::now_ms();
    let task_id = auto_man_install::util::new_id("job");
    let task = Task {
        schema_version: SCHEMA_VERSION,
        interface: Interface,
        task_id: task_id.clone(),
        idempotency_key: None,
        plan_id: "plan_seed".to_string(),
        op,
        id: package_id.to_string(),
        title: package_id.to_string(),
        target: ProviderRef {
            provider: "nix".to_string(),
            package_id: package_id.to_string(),
            source: None,
            scope: Scope::User,
        },
        state,
        created_at_ms: now,
        updated_at_ms: now,
        attempts: 1,
        target_version: None,
        state_token: None,
        before: None,
        after: None,
        outcome: None,
        progress: None,
        failure: None,
        recovered: false,
        events: Vec::new(),
    };
    let mapping = Mapping {
        provider: "nix".to_string(),
        package_id: package_id.to_string(),
        source: None,
        scope: Scope::User,
        platform: None,
        version: None,
        support: Support { install: true, update: true, uninstall: true },
    };
    file.tasks.push(TaskRecord { task, mapping, resolution: Resolution::default() });
    f.svc.store.save(&file).unwrap();
    task_id
}

#[test]
fn v05_interrupted_work_is_settled_from_actual_state() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    // The host manager committed, the task log did not.
    f.fake.lock().unwrap().installed.insert("helix".to_string(), ("1.0.0".to_string(), Ownership::Managed));
    let committed = seed_in_flight(&f, Op::Install, "helix", TaskState::Running);
    // Nothing was committed.
    let uncommitted = seed_in_flight(&f, Op::Install, "rust", TaskState::Reconciling);

    let list = f.svc.drive().unwrap();
    let a = list.tasks.iter().find(|x| x.task_id == committed).unwrap();
    assert_eq!(a.state, TaskState::Succeeded);
    assert!(a.recovered);
    assert_eq!(a.after.as_ref().unwrap().version.as_deref(), Some("1.0.0"));
    let b = list.tasks.iter().find(|x| x.task_id == uncommitted).unwrap();
    assert_eq!(b.state, TaskState::Interrupted);
    assert!(b.recovered);
    assert_eq!(b.failure.as_ref().unwrap().code, Code::Interrupted);
    assert!(b.failure.as_ref().unwrap().retryable);
    assert!(f.fake.lock().unwrap().calls.iter().all(|c| !c.starts_with("execute")), "recovery replays nothing");
    eprintln!("v05b {} ms", t.elapsed().as_millis());
}

#[test]
fn v04_profile_lock_serializes_writers_across_threads() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    let plan = install(&f.svc, "helix").unwrap();
    let holder = f.svc.store.lock().unwrap();
    f.svc.lock_timeout = Duration::from_millis(120);
    assert!(f.svc.is_driving());
    let start = Instant::now();
    let e = f.svc.submit(&plan.plan_id, None, false).unwrap_err();
    assert_eq!(e.code, Code::ProfileBusy);
    assert!(start.elapsed() >= Duration::from_millis(110), "the waiter waits for its timeout");
    drop(holder);
    assert!(!f.svc.is_driving());

    // Two writers, one key: exactly one task.
    let (a, b) = (plan.plan_id.clone(), plan.plan_id.clone());
    f.svc.lock_timeout = Duration::from_secs(5);
    let mut s2 = InstallService::with_providers(
        f.svc.store.dir.clone(),
        f.svc.catalog_path.clone(),
        vec![Box::new(FakeProvider(f.fake.clone()))],
    )
    .unwrap();
    s2.lock_timeout = Duration::from_secs(5);
    let s1 = InstallService::with_providers(
        f.svc.store.dir.clone(),
        f.svc.catalog_path.clone(),
        vec![Box::new(FakeProvider(f.fake.clone()))],
    )
    .unwrap();
    let h1 = std::thread::spawn(move || s1.submit(&a, Some("same"), false));
    let h2 = std::thread::spawn(move || s2.submit(&b, Some("same"), false));
    let (r1, r2) = (h1.join().unwrap(), h2.join().unwrap());
    let created: Vec<&SubmitReceipt> = [&r1, &r2].iter().filter_map(|r| r.as_ref().ok())
        .filter(|r| r.status == SubmitStatus::Created).collect();
    let existing: Vec<&SubmitReceipt> = [&r1, &r2].iter().filter_map(|r| r.as_ref().ok())
        .filter(|r| r.status == SubmitStatus::Existing).collect();
    assert_eq!((created.len(), existing.len()), (1, 1), "one task is created and the duplicate returns it: {r1:?} {r2:?}");
    assert_eq!(created[0].task_id, existing[0].task_id);
    assert_eq!(f.svc.tasks().unwrap().tasks.len(), 1);
    eprintln!("v04c {} ms", t.elapsed().as_millis());
}

#[test]
fn v06_damaged_records_are_never_read_as_empty() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    assert!(f.svc.tasks().unwrap().tasks.is_empty(), "a missing store is a first run");
    std::fs::write(f.svc.store.dir.join("tasks.json"), "{ truncated").unwrap();
    assert_eq!(f.svc.tasks().unwrap_err().code, Code::CorruptState);
    assert_eq!(f.svc.inventory().unwrap_err().code, Code::CorruptState);
    assert_eq!(f.svc.drive().unwrap_err().code, Code::CorruptState);
    std::fs::write(f.svc.store.dir.join("tasks.json"), r#"{"schema":"other/9","tasks":[]}"#).unwrap();
    assert_eq!(f.svc.tasks().unwrap_err().code, Code::CorruptState);
    assert_eq!(std::fs::read_to_string(f.svc.store.dir.join("tasks.json")).unwrap(), r#"{"schema":"other/9","tasks":[]}"#, "the damaged file is left for inspection");
    eprintln!("v06 {} ms", t.elapsed().as_millis());
}

#[test]
fn v03_uninstall_keeps_unrelated_entries_and_never_elevates() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    {
        let mut s = f.fake.lock().unwrap();
        s.installed.insert("other".to_string(), ("1.0".to_string(), Ownership::Managed));
        s.installed.insert("helix".to_string(), ("1.0.0".to_string(), Ownership::Managed));
    }
    let plan = f.svc.plan(&PlanRequest { op: Op::Uninstall, id: "helix".to_string(), scope: None }).unwrap();
    assert!(!plan.requires_elevation);
    submit(&f.svc, &plan, None).unwrap();
    {
        let s = f.fake.lock().unwrap();
        assert!(!s.installed.contains_key("helix"));
        assert!(s.installed.contains_key("other"), "unrelated software is untouched");
        assert!(s.calls.iter().filter(|c| c.starts_with("execute")).all(|c| !c.contains("sudo")), "no elevation is requested");
    }
    let view = json!(f.svc.inventory().unwrap());
    assert_eq!(view["interface"], INTERFACE);
    eprintln!("v03 {} ms", t.elapsed().as_millis());
}

/// A preview is one-shot, so a retry makes a fresh one; the key still names
/// the first task, and only for the same operation.
#[test]
fn v08_same_key_across_fresh_previews_names_the_first_task() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    let first = install(&f.svc, "helix").unwrap();
    let a = f.svc.submit(&first.plan_id, Some("retry-1"), false).unwrap();
    assert_eq!(a.status, SubmitStatus::Created);

    // Nothing ran yet, so the same request previews again.
    let again = install(&f.svc, "helix").unwrap();
    assert_ne!(again.plan_id, first.plan_id);
    let b = f.svc.submit(&again.plan_id, Some("retry-1"), true).unwrap();
    assert_eq!(b.status, SubmitStatus::Existing);
    assert_eq!(b.task_id, a.task_id, "the key still names the first task");
    assert_eq!(b.state, Some(TaskState::Succeeded), "and the repeat drove it");
    assert_eq!(f.svc.tasks().unwrap().tasks.len(), 1, "the repeat made no second task");

    // The same key for another operation is a conflict, and nothing ran.
    let other = f.svc.plan(&PlanRequest { op: Op::Uninstall, id: "helix".to_string(), scope: None }).unwrap();
    assert_eq!(
        f.svc.submit(&other.plan_id, Some("retry-1"), true).unwrap_err().code,
        Code::IdempotencyConflict
    );
    assert_eq!(f.svc.tasks().unwrap().tasks.len(), 1);
    assert!(f.svc.catalog_view("helix").unwrap().entries[0].installed.is_some(), "the refused repeat uninstalled nothing");
    eprintln!("v08_same_key {} ms", t.elapsed().as_millis());
}

/// A worker that cannot take the profile reports that and only that; the
/// stored task waits for the next worker. (The submission's own answer when
/// its worker is busy is `settle_created`, unit-tested in `service.rs`.)
#[test]
fn v08_a_busy_worker_leaves_the_stored_task_waiting() {
    let t = Instant::now();
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    let plan = install(&f.svc, "helix").unwrap();
    let receipt = f.svc.submit(&plan.plan_id, None, false).unwrap();

    let holder = f.svc.store.lock().unwrap();
    f.svc.lock_timeout = Duration::from_millis(50);
    assert_eq!(f.svc.drive().unwrap_err().code, Code::ProfileBusy);
    drop(holder);
    assert_eq!(f.svc.task(&receipt.task_id).unwrap().state, TaskState::Queued);

    f.svc.lock_timeout = Duration::from_secs(5);
    let list = f.svc.drive().unwrap();
    assert_eq!(list.tasks[0].state, TaskState::Succeeded, "the next worker runs it");
    eprintln!("v08_busy_worker {} ms", t.elapsed().as_millis());
}

const AUTONIX_READONLY_CATALOG: &str = r#"{
  "schema_version": "autonix.software-catalog/v1",
  "image_role": "target",
  "read_only": true,
  "writable_install_supported": false,
  "required_capabilities": ["web.browser", "text.edit"],
  "flake_lock_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "nixpkgs_url": "github:NixOS/nixpkgs/nixos-unstable",
  "nixpkgs_nar_hash": "sha256-test",
  "entries": [
    {
      "id": "firefox",
      "title": "Firefox",
      "summary": "Web browser enabled by default in Live and installed sessions.",
      "keywords": ["browser", "firefox"],
      "category": "desktop-base",
      "item_kind": "application",
      "provider": "nixos-module",
      "image_role": "shared",
      "scope": "system",
      "support_status": "preinstalled",
      "capabilities": ["web.browser"],
      "source": "module-option",
      "nix_attr": "firefox",
      "platforms": {"linux-x86_64": {"provider": "nixos-module", "attr": "firefox", "installable": false}},
      "version": "133.0",
      "store_path": "/nix/store/000-firefox-133.0",
      "present_in_image": true,
      "installed_state": "image-preinstalled",
      "installable_now": false
    },
    {
      "id": "neovim-vim",
      "title": "Neovim (vim alias)",
      "summary": "CLI editor preinstalled in base image.",
      "keywords": ["vim", "neovim"],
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
      "id": "install-aunix",
      "title": "Install Aunix (Calamares)",
      "summary": "Live-only graphical system installer.",
      "keywords": ["installer", "live"],
      "category": "live-only",
      "item_kind": "application",
      "provider": "calamares",
      "image_role": "live-only",
      "scope": "system",
      "support_status": "live-only",
      "capabilities": ["installer.live"],
      "source": "live-installer",
      "nix_attr": null,
      "platforms": {"linux-x86_64": {"provider": "calamares", "attr": null, "installable": false}},
      "version": null,
      "store_path": null,
      "present_in_image": false,
      "installed_state": "not-in-this-role",
      "installable_now": false
    },
    {
      "id": "dev-rust",
      "title": "Rust Development Suite",
      "summary": "Optional user-scope Rust toolchain bundle catalog entry.",
      "keywords": ["rust", "cargo"],
      "category": "install-optional",
      "item_kind": "environment",
      "provider": "autonix-catalog",
      "image_role": "optional",
      "scope": "user",
      "support_status": "catalog-only-not-installable",
      "capabilities": [],
      "source": "catalog-only",
      "nix_attr": null,
      "platforms": {"linux-x86_64": {"provider": "autonix-catalog", "attr": null, "installable": false}},
      "version": null,
      "store_path": null,
      "present_in_image": false,
      "installed_state": "not-installed-catalog-only",
      "installable_now": false
    }
  ]
}"#;

#[test]
fn v01_autonix_v1_readonly_catalog_projects_and_blocks_all_writes() {
    let t = Instant::now();
    let mut f = fixture(AUTONIX_READONLY_CATALOG);
    linux(&mut f.svc);

    let view1 = f.svc.catalog_view("").unwrap();
    let view2 = f.svc.catalog_view("").unwrap();
    assert!(view1.catalog_revision.starts_with("autonix-v1-target-"));
    assert_eq!(
        view1.catalog_revision, view2.catalog_revision,
        "deterministic revision across equal inputs"
    );
    assert_eq!(view1.entries.len(), 4);

    let firefox = entry_of(&view1, "firefox");
    assert_eq!(firefox.availability, Availability::Unsupported);
    assert_eq!(firefox.reason, Some(Code::NotManaged));
    assert!(firefox.actions.is_empty());

    let neovim = entry_of(&view1, "neovim-vim");
    assert_eq!(neovim.item_kind, ItemKind::SystemComponent);
    assert_eq!(neovim.reason, Some(Code::NotManaged));
    assert!(neovim.actions.is_empty());

    let installer = entry_of(&view1, "install-aunix");
    assert_eq!(installer.reason, Some(Code::NotManaged));
    assert!(installer.actions.is_empty());

    let dev_rust = entry_of(&view1, "dev-rust");
    assert_eq!(dev_rust.reason, Some(Code::ProviderMismatch));
    assert!(dev_rust.actions.is_empty());

    assert_eq!(install(&f.svc, "firefox").unwrap_err().code, Code::NotManaged);
    assert_eq!(
        f.svc
            .plan(&PlanRequest { op: Op::Uninstall, id: "neovim-vim".into(), scope: None })
            .unwrap_err()
            .code,
        Code::NotManaged
    );
    assert_eq!(
        install(&f.svc, "install-aunix").unwrap_err().code,
        Code::NotManaged
    );
    assert_eq!(
        install(&f.svc, "dev-rust").unwrap_err().code,
        Code::UnsupportedAction
    );
    let exec_calls: Vec<_> = f
        .fake
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| c.starts_with("execute"))
        .cloned()
        .collect();
    assert!(exec_calls.is_empty(), "read-only catalog must not execute writes: {exec_calls:?}");
    eprintln!("v01_autonix_ro {} ms", t.elapsed().as_millis());
}

#[test]
fn v01_autonix_v1_writable_optional_item_plans_and_invalidates_on_revision_change() {
    let t = Instant::now();
    let rw_catalog = r#"{
      "schema_version": "autonix.software-catalog/v1",
      "image_role": "target",
      "read_only": false,
      "writable_install_supported": true,
      "required_capabilities": [],
      "flake_lock_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
      "entries": [
        {
          "id": "helix",
          "title": "Helix",
          "summary": "Modal editor",
          "keywords": ["editor", "helix"],
          "category": "install-optional",
          "item_kind": "application",
          "provider": "nixpkgs",
          "image_role": "optional",
          "scope": "user",
          "support_status": "optional-installable",
          "capabilities": [],
          "source": "nixpkgs",
          "nix_attr": "helix",
          "platforms": {"linux-x86_64": {"provider": "nixpkgs", "attr": "helix", "installable": true}},
          "version": null,
          "store_path": "/nix/store/fake-uninstalled-hint-ignored",
          "present_in_image": false,
          "installed_state": "not-installed-optional",
          "installable_now": true
        },
        {
          "id": "dev-rust",
          "title": "Rust Suite",
          "summary": "Catalog only",
          "keywords": ["rust"],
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
    let mut f = fixture(rw_catalog);
    linux(&mut f.svc);

    let view = f.svc.catalog_view("").unwrap();
    let helix = entry_of(&view, "helix");
    assert_eq!(helix.availability, Availability::Supported);
    assert_eq!(helix.actions, vec![Op::Install]);
    let rust = entry_of(&view, "dev-rust");
    assert_eq!(rust.reason, Some(Code::UnsupportedAction));
    assert!(rust.actions.is_empty());

    // Mutate catalog flake_lock_sha256 before submit -> stale plan rejected.
    let stale_plan = install(&f.svc, "helix").unwrap();
    std::fs::write(
        &f.svc.catalog_path,
        rw_catalog.replace(
            "1111111111111111111111111111111111111111111111111111111111111111",
            "2222222222222222222222222222222222222222222222222222222222222222",
        ),
    )
    .unwrap();
    assert_eq!(
        submit(&f.svc, &stale_plan, None).unwrap_err().code,
        Code::StateChanged
    );

    // Fresh plan succeeds after re-reading updated catalog.
    let fresh = install(&f.svc, "helix").unwrap();
    let receipt = submit(&f.svc, &fresh, None).unwrap();
    assert_eq!(receipt.state, Some(TaskState::Succeeded));
    eprintln!("v01_autonix_rw {} ms", t.elapsed().as_millis());
}

#[test]
fn v01_autonix_v1_rejects_corrupt_unknown_duplicate_and_role_mismatch() {
    use auto_man_install::catalog::parse_catalog_for_role;

    let t = Instant::now();
    // 1. Conflicting schema + schema_version
    let conflicting = AUTONIX_READONLY_CATALOG.replace(
        "\"schema_version\":",
        "\"schema\": \"auto-install-catalog/1\",\n  \"schema_version\":",
    );
    assert_eq!(parse_catalog_for_role(&conflicting, None).unwrap_err().code, Code::InvalidSchema);

    // 2. Unknown schema_version
    let unknown_ver = AUTONIX_READONLY_CATALOG.replace("autonix.software-catalog/v1", "autonix.software-catalog/v9");
    assert_eq!(parse_catalog_for_role(&unknown_ver, None).unwrap_err().code, Code::InvalidSchema);

    // 3. Empty entries
    let empty_entries = AUTONIX_READONLY_CATALOG.split("\"entries\":").next().unwrap().to_string() + "\"entries\": []}";
    assert_eq!(parse_catalog_for_role(&empty_entries, None).unwrap_err().code, Code::InvalidSchema);

    // 4. Duplicate entry ID
    let dup_id = AUTONIX_READONLY_CATALOG.replace("\"id\": \"neovim-vim\"", "\"id\": \"firefox\"");
    assert_eq!(parse_catalog_for_role(&dup_id, None).unwrap_err().code, Code::InvalidSchema);

    // 5. Image role mismatch against expected role (`live` expected, `target` given)
    assert_eq!(
        parse_catalog_for_role(AUTONIX_READONLY_CATALOG, Some("live"))
            .unwrap_err()
            .code,
        Code::InvalidSchema
    );

    // 6. Live-only entry marked present_in_image inside a target catalog
    let bad_live_in_target = AUTONIX_READONLY_CATALOG.replace(
        "\"installed_state\": \"not-in-this-role\"",
        "\"installed_state\": \"image-preinstalled\"",
    );
    // Flip install-aunix present_in_image=true cleanly
    let mut val: Value = serde_json::from_str(&bad_live_in_target).unwrap();
    val["entries"][2]["present_in_image"] = json!(true);
    assert_eq!(
        parse_catalog_for_role(&val.to_string(), None).unwrap_err().code,
        Code::InvalidSchema
    );

    // 7. Optional entry marked present_in_image
    let mut val_opt: Value = serde_json::from_str(AUTONIX_READONLY_CATALOG).unwrap();
    val_opt["entries"][3]["present_in_image"] = json!(true);
    assert_eq!(
        parse_catalog_for_role(&val_opt.to_string(), None).unwrap_err().code,
        Code::InvalidSchema
    );

    // 8. Service rejects damaged catalog before any provider calls
    let mut f = fixture(&dup_id);
    linux(&mut f.svc);
    assert_eq!(f.svc.catalog_view("").unwrap_err().code, Code::InvalidSchema);
    assert!(f.fake.lock().unwrap().calls.is_empty());
    eprintln!("v01_autonix_neg {} ms", t.elapsed().as_millis());
}

fn queued_fixture(op: Op) -> Fixture {
    let mut f = fixture(CATALOG);
    linux(&mut f.svc);
    if op != Op::Install {
        f.fake.lock().unwrap().installed.insert("helix".into(), ("1".into(), Ownership::Managed));
    }
    let plan = f.svc.plan(&PlanRequest { op, id: "helix".into(), scope: None }).unwrap();
    f.svc.submit(&plan.plan_id, None, false).unwrap();
    f
}

#[test]
fn queued_writes_recover_from_persisted_intent_without_replay() {
    let start = Instant::now();
    for op in [Op::Install, Op::Update, Op::Uninstall] {
        for stop in [None, Some(false), Some(true)] {
            let f = queued_fixture(op);
            f.fake.lock().unwrap().interrupt = stop;
            let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.svc.drive().unwrap()));
            assert_eq!(first.is_err(), stop.is_some());
            let disk = f.svc.store.load().unwrap().tasks.remove(0).task;
            assert_eq!(disk.state, if stop.is_some() { TaskState::Running } else { TaskState::Succeeded });
            assert_eq!(disk.before.is_some(), op != Op::Install);
            f.fake.lock().unwrap().interrupt = None;
            let task = f.svc.drive().unwrap().tasks.remove(0);
            assert_eq!(task.recovered, stop.is_some());
            assert_eq!(task.state, if stop == Some(false) { TaskState::Interrupted } else { TaskState::Succeeded });
            assert_eq!(f.fake.lock().unwrap().calls.iter().filter(|c| c.starts_with("execute:")).count(), 1);
        }
    }
    eprintln!("queued recovery {:?}", start.elapsed());
}

#[test]
fn queued_writes_fail_closed_if_identity_changes_after_submit() {
    let start = Instant::now();
    for op in [Op::Install, Op::Update, Op::Uninstall] {
        // Same version and provider token, different ownership. Also cover token drift.
        for (version, owner) in [("1", Ownership::External), ("9", Ownership::Managed)] {
            let f = queued_fixture(op);
            f.fake.lock().unwrap().installed.insert("helix".into(), (version.into(), owner));
            let task = f.svc.drive().unwrap().tasks.remove(0);
            assert_eq!(task.state, TaskState::Failed);
            assert_eq!(task.failure.unwrap().code, Code::StateChanged);
            let s = f.fake.lock().unwrap();
            assert!(s.calls.iter().all(|c| !c.starts_with("execute:")));
            assert_eq!(s.installed["helix"], (version.into(), owner));
        }
    }
    let f = queued_fixture(Op::Uninstall);
    std::fs::write(f._dir.path().join("catalog.json"), CATALOG.replace("nixpkgs", "other")).unwrap();
    let task = f.svc.drive().unwrap().tasks.remove(0);
    assert_eq!(task.failure.unwrap().code, Code::StateChanged);
    assert!(f.fake.lock().unwrap().calls.iter().all(|c| !c.starts_with("execute:")));
    eprintln!("queued stale {:?}", start.elapsed());
}

#[test]
fn failed_journal_write_never_replays_a_committed_change() {
    let start = Instant::now();
    for after in [false, true] {
        let f = queued_fixture(Op::Install);
        let path = f._dir.path().join("state").join(format!("tasks.tmp-{}", std::process::id()));
        if after {
            f.fake.lock().unwrap().block_save = Some(path.clone());
        } else {
            std::fs::create_dir(&path).unwrap();
        }
        assert!(f.svc.drive().is_err());
        let disk = f.svc.store.load().unwrap().tasks.remove(0).task;
        assert_eq!(disk.state, if after { TaskState::Running } else { TaskState::Queued });
        assert_eq!(f.fake.lock().unwrap().installed.contains_key("helix"), after);
        std::fs::remove_dir(path).unwrap();
        let task = f.svc.drive().unwrap().tasks.remove(0);
        assert_eq!(task.state, TaskState::Succeeded);
        assert_eq!(task.recovered, after);
        assert_eq!(f.fake.lock().unwrap().calls.iter().filter(|c| c.starts_with("execute:")).count(), 1);
    }
    eprintln!("journal failure {:?}", start.elapsed());
}
