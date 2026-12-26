//! PLAN-007 V-01..V-08 verification suite over real `InstallService` and a
//! controlled file-backing test provider (no network, no implicit downloads).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use auto_man_install::contract::{
    Availability, Catalog, CatalogItem, Code, InstallError, InstalledEntry, ItemKind, Mapping, Op,
    Ownership, Platform, ProcessOutcome, ProviderRef, Result, Scope, SubmitStatus, Support, Task,
    TaskState, CATALOG_SCHEMA, INTERFACE,
};
use auto_man_install::provider::{InstallProvider, Observation, Resolution};
use auto_man_install::service::InstallService;
use auto_man_install_ui::{
    http_host, CallerAuth, InstallUiSession, PolicyConfig, PolicyEntry, ViewMode,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct MockState {
    installed: BTreeMap<String, (String, Ownership)>,
    fail_next: bool,
    delay: Duration,
}

struct FileBackedProvider {
    root: PathBuf,
    state: Arc<Mutex<MockState>>,
    in_flight: Arc<AtomicBool>,
}

impl FileBackedProvider {
    fn new(root: PathBuf) -> (Self, Arc<Mutex<MockState>>) {
        let mut installed = BTreeMap::new();
        // Preinstalled system Neovim (read-only)
        installed.insert("neovim".to_owned(), ("0.10.2".to_owned(), Ownership::System));
        let state = Arc::new(Mutex::new(MockState {
            installed,
            fail_next: false,
            delay: Duration::ZERO,
        }));
        (
            Self {
                root,
                state: Arc::clone(&state),
                in_flight: Arc::new(AtomicBool::new(false)),
            },
            state,
        )
    }

    fn marker(&self, pkg: &str) -> PathBuf {
        self.root.join(format!("{pkg}.version"))
    }
}

impl InstallProvider for FileBackedProvider {
    fn id(&self) -> &'static str {
        "nix"
    }

    fn availability(&self) -> Result<()> {
        Ok(())
    }

    fn inventory(&self) -> Result<Vec<InstalledEntry>> {
        let st = self.state.lock().unwrap();
        Ok(st
            .installed
            .iter()
            .map(|(pkg, (ver, own))| InstalledEntry {
                package: ProviderRef {
                    provider: "nix".to_owned(),
                    package_id: pkg.clone(),
                    source: None,
                    scope: if *own == Ownership::System { Scope::System } else { Scope::User },
                },
                catalog_id: Some(pkg.clone()),
                version: Some(ver.clone()),
                previous_version: None,
                display_name: Some(pkg.clone()),
                install_path: None,
                ownership: *own,
                actions: if *own == Ownership::Managed {
                    vec![Op::Update, Op::Uninstall]
                } else {
                    vec![]
                },
            })
            .collect())
    }

    fn observe(&self, mapping: &Mapping) -> Result<Observation> {
        let st = self.state.lock().unwrap();
        let installed = st.installed.get(&mapping.package_id).map(|(ver, own)| InstalledEntry {
            package: ProviderRef {
                provider: mapping.provider.clone(),
                package_id: mapping.package_id.clone(),
                source: mapping.source.clone(),
                scope: mapping.scope,
            },
            catalog_id: Some(mapping.package_id.clone()),
            version: Some(ver.clone()),
            previous_version: None,
            display_name: None,
            install_path: None,
            ownership: *own,
            actions: if *own == Ownership::Managed {
                vec![Op::Update, Op::Uninstall]
            } else {
                vec![]
            },
        });
        let tok = format!("{:?}", installed.as_ref().and_then(|e| e.version.as_deref()));
        Ok(Observation { state_token: tok, installed })
    }

    fn resolve(&self, _op: Op, mapping: &Mapping, _observed: &Observation) -> Result<Resolution> {
        Ok(Resolution {
            target_version: mapping.version.clone(),
            estimated_download_bytes: None,
            requires_elevation: false,
            install_path: None,
            detail: serde_json::json!({}),
        })
    }

    fn execute(&self, task: &Task, resolution: &Resolution) -> Result<ProcessOutcome> {
        self.in_flight.store(true, Ordering::SeqCst);
        let delay = self.state.lock().unwrap().delay;
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let mut st = self.state.lock().unwrap();
        if st.fail_next {
            st.fail_next = false;
            self.in_flight.store(false, Ordering::SeqCst);
            return Err(InstallError::new(Code::ProviderFailed, "simulated provider error"));
        }
        let pkg = &task.target.package_id;
        match task.op {
            Op::Install | Op::Update => {
                let ver = resolution
                    .target_version
                    .clone()
                    .unwrap_or_else(|| "1.0.0".to_owned());
                std::fs::write(self.marker(pkg), &ver).unwrap();
                st.installed.insert(pkg.clone(), (ver, Ownership::Managed));
            }
            Op::Uninstall => {
                let _ = std::fs::remove_file(self.marker(pkg));
                st.installed.remove(pkg);
            }
        }
        self.in_flight.store(false, Ordering::SeqCst);
        Ok(ProcessOutcome {
            program: "mock-nix".to_owned(),
            argv: vec![task.op.as_str().to_owned(), pkg.clone()],
            exit_code: Some(0),
            stdout_tail: Some("ok".to_owned()),
            stderr_tail: None,
        })
    }

    fn desired_met(&self, task: &Task, observed: &Observation) -> bool {
        match task.op {
            Op::Uninstall => observed.installed.is_none(),
            Op::Install | Op::Update => observed.installed.is_some(),
        }
    }
}

fn current_platform() -> Platform {
    Platform {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        distro: None,
    }
}

fn write_catalog(path: &Path, revision: &str, sample_version: &str) {
    let cur = current_platform();
    let other_os = if cur.os == "linux" { "windows" } else { "linux" };
    let catalog = Catalog {
        schema: CATALOG_SCHEMA.to_owned(),
        revision: revision.to_owned(),
        items: vec![
            CatalogItem {
                id: "neovim".to_owned(),
                title: "Neovim".to_owned(),
                title_zh: None,
                summary: "系统预装文本编辑器".to_owned(),
                icon: None,
                category: None,
                release_notes: None,
                keywords: vec!["editor".to_owned(), "编辑器".to_owned()],
                item_kind: ItemKind::SystemComponent,
                mappings: vec![Mapping {
                    provider: "nix".to_owned(),
                    package_id: "neovim".to_owned(),
                    source: None,
                    scope: Scope::System,
                    platform: Some(cur.clone()),
                    support: Support { install: false, update: false, uninstall: false },
                    version: Some("0.10.2".to_owned()),
                }],
            },
            CatalogItem {
                id: "sample-note".to_owned(),
                title: "Sample Note".to_owned(),
                title_zh: None,
                summary: "用户级隔离样本笔记".to_owned(),
                icon: None,
                category: None,
                release_notes: None,
                keywords: vec!["notes".to_owned(), "笔记".to_owned()],
                item_kind: ItemKind::Application,
                mappings: vec![Mapping {
                    provider: "nix".to_owned(),
                    package_id: "sample-note".to_owned(),
                    source: None,
                    scope: Scope::User,
                    platform: Some(cur.clone()),
                    support: Support { install: true, update: true, uninstall: true },
                    version: Some(sample_version.to_owned()),
                }],
            },
            CatalogItem {
                id: "rust-suite".to_owned(),
                title: "Rust Dev Suite".to_owned(),
                title_zh: None,
                summary: "开发环境套件（S2 暂不提供安装）".to_owned(),
                icon: None,
                category: None,
                release_notes: None,
                keywords: vec!["rust".to_owned(), "dev".to_owned()],
                item_kind: ItemKind::Environment,
                mappings: vec![Mapping {
                    provider: "nix".to_owned(),
                    package_id: "rust-suite".to_owned(),
                    source: None,
                    scope: Scope::User,
                    platform: Some(cur),
                    support: Support { install: false, update: false, uninstall: false },
                    version: None,
                }],
            },
            CatalogItem {
                id: "other-os-app".to_owned(),
                title: "Other OS App".to_owned(),
                title_zh: None,
                summary: "跨平台不可用示例".to_owned(),
                icon: None,
                category: None,
                release_notes: None,
                keywords: vec!["unsupported".to_owned()],
                item_kind: ItemKind::Application,
                mappings: vec![Mapping {
                    provider: "nix".to_owned(),
                    package_id: "other-os-app".to_owned(),
                    source: None,
                    scope: Scope::User,
                    platform: Some(Platform {
                        os: other_os.to_owned(),
                        arch: "x86_64".to_owned(),
                        distro: None,
                    }),
                    support: Support { install: true, update: false, uninstall: true },
                    version: Some("1.0.0".to_owned()),
                }],
            },
        ],
    };
    std::fs::write(path, serde_json::to_string_pretty(&catalog).unwrap()).unwrap();
}

fn setup() -> (tempfile::TempDir, Arc<InstallService>, Arc<InstallUiSession>, Arc<Mutex<MockState>>, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let cat_path = dir.path().join("catalog.json");
    let pkg_root = dir.path().join("pkgs");
    std::fs::create_dir_all(&pkg_root).unwrap();
    write_catalog(&cat_path, "rev-1", "1.0.0");
    let (prov, mock) = FileBackedProvider::new(pkg_root);
    let svc = Arc::new(InstallService::with_providers(&state_dir, &cat_path, vec![Box::new(prov)]).unwrap());
    let ro_ops: BTreeSet<String> = ["search", "inventory", "task"].into_iter().map(str::to_owned).collect();
    let rw_ops: BTreeSet<String> = ["search", "inventory", "plan", "submit", "task", "retry"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let policy = Arc::new(PolicyConfig {
        entries: vec![
            PolicyEntry { cred: "rw-cred".to_owned(), principal: "app-owner".to_owned(), operations: rw_ops },
            PolicyEntry { cred: "ro-cred".to_owned(), principal: "fp-readonly".to_owned(), operations: ro_ops },
        ],
    });
    let sess = Arc::new(InstallUiSession::new(Arc::clone(&svc), policy));
    (dir, svc, sess, mock, state_dir, cat_path)
}

#[test]
fn v01_search_chinese_english_and_enter_opens_detail_without_installing() {
    let t = Instant::now();
    let (_d, svc, sess, _m, _sd, _cp) = setup();
    let auth = CallerAuth::new("rw-cred");

    let zh = sess.search(&auth, "笔记").unwrap();
    assert_eq!(zh.entries.len(), 1);
    assert_eq!(zh.entries[0].id, "sample-note");

    let en = sess.search(&auth, "editor").unwrap();
    assert_eq!(en.entries[0].id, "neovim");

    let none = sess.search(&auth, "; rm -rf /").unwrap();
    assert!(none.entries.is_empty());

    let unsup = sess.search(&auth, "unsupported").unwrap();
    assert_eq!(unsup.entries[0].availability, Availability::Unsupported);

    sess.search(&auth, "笔记").unwrap();
    let opened = sess.press_enter_open_detail().unwrap();
    assert_eq!(opened, "sample-note");
    assert_eq!(sess.state().view, ViewMode::Detail("sample-note".to_owned()));
    assert!(svc.tasks().unwrap().tasks.is_empty(), "Enter must not submit an install");
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[test]
fn v02_system_readonly_and_user_scope_distinction() {
    let (_d, _svc, sess, _m, _sd, _cp) = setup();
    let auth = CallerAuth::new("rw-cred");
    let view = sess.search(&auth, "").unwrap();

    let nvim = view.entries.iter().find(|e| e.id == "neovim").unwrap();
    assert!(nvim.actions.is_empty(), "system Neovim must be read-only");
    assert_eq!(nvim.installed.as_ref().unwrap().ownership, Ownership::System);

    let rust = view.entries.iter().find(|e| e.id == "rust-suite").unwrap();
    assert!(rust.actions.is_empty(), "S2 environment must expose no fake install action");

    let sample = view.entries.iter().find(|e| e.id == "sample-note").unwrap();
    assert!(sample.actions.contains(&Op::Install));
    let plan = sess.plan_action(&auth, "sample-note", Op::Install, Some(Scope::User)).unwrap();
    assert_eq!(plan.estimated_download_bytes, None, "unknown download size must stay None");
}

#[test]
fn v03_out_of_order_query_stale_plan_and_duplicate_submit() {
    let (_d, svc, sess, _m, _sd, cat_path) = setup();
    let auth = CallerAuth::new("rw-cred");

    let view_a = sess.search(&auth, "neovim").unwrap();
    let rev_a = sess.begin_search("neovim");
    let rev_b = sess.begin_search("笔记");
    let view_b = svc.catalog_view("笔记").unwrap();
    assert!(rev_b > rev_a);
    assert!(sess.apply_search_response(rev_b, view_b));
    assert!(!sess.apply_search_response(rev_a, view_a), "late response for A must be dropped");
    assert_eq!(sess.state().selected_id.as_deref(), Some("sample-note"));

    let plan = sess.plan_action(&auth, "sample-note", Op::Install, Some(Scope::User)).unwrap();
    // Simulate catalog revision advancing after plan preview
    write_catalog(&cat_path, "rev-2", "1.1.0");
    sess.search(&auth, "笔记").unwrap();
    let err = sess.submit_action(&auth, &plan.plan_id, Some("idem-1")).unwrap_err();
    assert_eq!(err.code, Code::StateChanged);

    // Fresh plan + idempotent duplicate submit
    let fresh = sess.plan_action(&auth, "sample-note", Op::Install, Some(Scope::User)).unwrap();
    let r1 = sess.submit_action(&auth, &fresh.plan_id, Some("idem-dup")).unwrap();
    let r2 = sess.submit_action(&auth, &fresh.plan_id, Some("idem-dup")).unwrap();
    sess.wait_for_background_worker();
    assert_eq!(r1.task_id, r2.task_id);
    assert_eq!(r2.status, SubmitStatus::Existing);
    assert_eq!(svc.tasks().unwrap().tasks.len(), 1);
}

#[test]
fn v04_isolated_install_update_uninstall_and_independent_readback() {
    let (_d, svc, sess, mock, state_dir, cat_path) = setup();
    let auth = CallerAuth::new("rw-cred");

    let p_inst = sess.plan_action(&auth, "sample-note", Op::Install, Some(Scope::User)).unwrap();
    let r_inst = sess.submit_action(&auth, &p_inst.plan_id, Some("k-inst")).unwrap();
    sess.wait_for_background_worker();
    assert_eq!(svc.task(&r_inst.task_id).unwrap().state, TaskState::Succeeded);

    // Independent process/service handle reads the same persisted task store
    let reader = InstallService::with_providers(&state_dir, &cat_path, vec![]).unwrap();
    assert_eq!(reader.task(&r_inst.task_id).unwrap().state, TaskState::Succeeded);

    // Simulated failure during update preserves prior version
    write_catalog(&cat_path, "rev-2", "2.0.0");
    mock.lock().unwrap().fail_next = true;
    let p_fail = sess.plan_action(&auth, "sample-note", Op::Update, Some(Scope::User)).unwrap();
    let r_fail = sess.submit_action(&auth, &p_fail.plan_id, Some("k-upd-fail")).unwrap();
    sess.wait_for_background_worker();
    assert_eq!(svc.task(&r_fail.task_id).unwrap().state, TaskState::Failed);
    assert_eq!(mock.lock().unwrap().installed["sample-note"].0, "1.0.0");

    // Retry succeeds
    let p_retry = sess.retry_task(&auth, &r_fail.task_id).unwrap();
    let r_retry = sess.submit_action(&auth, &p_retry.plan_id, Some("k-upd-ok")).unwrap();
    sess.wait_for_background_worker();
    assert_eq!(svc.task(&r_retry.task_id).unwrap().state, TaskState::Succeeded);
    assert_eq!(mock.lock().unwrap().installed["sample-note"].0, "2.0.0");

    // Uninstall
    let p_un = sess.plan_action(&auth, "sample-note", Op::Uninstall, Some(Scope::User)).unwrap();
    let r_un = sess.submit_action(&auth, &p_un.plan_id, Some("k-un")).unwrap();
    sess.wait_for_background_worker();
    assert_eq!(svc.task(&r_un.task_id).unwrap().state, TaskState::Succeeded);
    assert!(!mock.lock().unwrap().installed.contains_key("sample-note"));
}

#[test]
fn v05_window_close_keeps_background_task_alive_and_reopen_reconciles() {
    let (_d, svc, sess, mock, _sd, _cp) = setup();
    let auth = CallerAuth::new("rw-cred");
    mock.lock().unwrap().delay = Duration::from_millis(120);

    let plan = sess.plan_action(&auth, "sample-note", Op::Install, Some(Scope::User)).unwrap();
    let r = sess.submit_action(&auth, &plan.plan_id, Some("k-bg")).unwrap();
    sess.press_esc();
    sess.close_window();
    assert!(!sess.can_exit(), "host must stay alive while background worker runs");

    sess.wait_for_background_worker();
    assert!(sess.can_exit(), "host may exit cleanly once window closed and tasks idle");

    let (tasks, inv) = sess.reopen_and_reconcile(&auth).unwrap();
    assert_eq!(tasks.tasks.iter().find(|t| t.task_id == r.task_id).unwrap().state, TaskState::Succeeded);
    assert!(inv.entries.iter().any(|e| e.package.package_id == "sample-note"));
    assert_eq!(svc.task(&r.task_id).unwrap().state, TaskState::Succeeded);
}

#[test]
fn v06_keyboard_mouse_same_stable_id_and_focus_return() {
    let (_d, _svc, sess, _m, _sd, _cp) = setup();
    let auth = CallerAuth::new("rw-cred");
    sess.search(&auth, "").unwrap();
    sess.move_selection(1);
    let kb_id = sess.state().selected_id.clone().unwrap();
    sess.click_item(&kb_id).unwrap();
    assert_eq!(sess.state().selected_id.as_deref(), Some(kb_id.as_str()));

    sess.open_embedded_featurepack();
    sess.close_embedded_and_restore_focus();
    assert!(!sess.state().embedded_open);
    assert_eq!(sess.state().host_focus_restored_count, 1);
}

#[tokio::test]
async fn v07_http_host_health_bad_schema_and_packaging_contract() {
    let (_d, _svc, sess, _m, _sd, _cp) = setup();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(http_host::serve(listener, sess));

    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let resp = String::from_utf8_lossy(&buf);
    assert!(resp.contains("200 OK"), "{resp}");
    assert!(resp.contains(INTERFACE), "{resp}");

    let mut s2 = TcpStream::connect(addr).await.unwrap();
    s2.write_all(b"GET /api/catalog?interface_version=auto.install/99&cred=rw-cred HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await.unwrap();
    let mut buf2 = Vec::new();
    s2.read_to_end(&mut buf2).await.unwrap();
    let resp2 = String::from_utf8_lossy(&buf2);
    assert!(resp2.contains("400 Bad Request"), "{resp2}");

    srv.abort();

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let desktop = std::fs::read_to_string(repo_root.join("packaging/desktop/autonix-install.desktop")).unwrap();
    let nix = std::fs::read_to_string(repo_root.join("packaging/nix/auto-install-ui.nix")).unwrap();
    let pac = std::fs::read_to_string(repo_root.join("apps/install-ui/pac.at")).unwrap();
    assert!(desktop.contains("Exec=auto-install-ui-host"));
    assert!(nix.contains("auto-install-ui-host"));
    assert!(pac.contains("name: \"install-ui\""));
}

#[test]
fn v08_featurepack_readonly_and_wrong_version_zero_backend_calls() {
    let (_d, svc, sess, _m, _sd, _cp) = setup();
    let ro = CallerAuth::new("ro-cred");
    let bad_ver = CallerAuth { interface_version: "auto.install/99".to_owned(), cred: "rw-cred".to_owned() };
    let rw = CallerAuth::new("rw-cred");

    assert!(sess.plan_action(&ro, "sample-note", Op::Install, Some(Scope::User)).is_err());
    assert!(sess.launch_action(&ro, "sample-note").is_err());
    assert!(sess.plan_action(&bad_ver, "sample-note", Op::Install, Some(Scope::User)).is_err());
    assert_eq!(sess.backend_call_count(), 0, "unauthorized or wrong-version calls must never hit backend");

    let plan = sess.plan_action(&rw, "sample-note", Op::Install, Some(Scope::User)).unwrap();
    let receipt = sess.submit_action(&rw, &plan.plan_id, Some("k-fp")).unwrap();
    sess.wait_for_background_worker();
    assert_eq!(sess.task(&ro, &receipt.task_id).unwrap().task_id, receipt.task_id);
    assert_eq!(svc.task(&receipt.task_id).unwrap().state, TaskState::Succeeded);
}
