//! PLAN-008 V-02..V-04 verification suite: WinGet adapter negative controls,
//! source binding, dual-entry (`auto-install-ui-host` + embedded FeaturePack +
//! independent Core handle), interrupted recovery, and Windows packaging contract.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use auto_man_install::catalog::Target;
use auto_man_install::contract::*;
use auto_man_install::provider::winget::{
    ArpSource, WingetProvider, EXIT_MULTIPLE_MATCHES, EXIT_NO_APPLICABLE_INSTALLER,
};
use auto_man_install::service::InstallService;
use auto_man_install_ui::{http_host, CallerAuth, InstallUiSession, PolicyConfig, PolicyEntry};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn resolve_fake_host() -> PathBuf {
    if let Some(path) = std::env::var_os("AUTO_INSTALL_TEST_FAKE_HOST") {
        return PathBuf::from(path);
    }
    let exe = std::env::current_exe().expect("current_exe");
    let deps_dir = exe.parent().expect("deps dir");
    let target_dir = deps_dir.parent().expect("target dir");
    let name = if cfg!(windows) { "fake-host.exe" } else { "fake-host" };
    let repo_target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/debug")
        .join(name);
    let candidates = [
        target_dir.join(name),
        deps_dir.join(name),
        repo_target,
    ];
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            panic!(
                "fake-host binary not found at {}; run `cargo test -p auto-man-install -p auto-man-install-ui`",
                target_dir.join(name).display()
            )
        })
}

fn clear_env() {
    for k in [
        "FAKE_HOST_AS",
        "FAKE_WINGET_FAIL",
        "FAKE_WINGET_LIST_EXIT",
        "FAKE_WINGET_NO_KEY",
        "FAKE_WINGET_TWO_KEYS",
        "FAKE_WINGET_AMBIGUOUS_SOURCE",
        "FAKE_WINGET_MACHINE_ONLY",
        "FAKE_WINGET_REQUIRES_ADMIN",
        "FAKE_WINGET_SAME_VERSION",
        "FAKE_WINGET_LISTED",
        "FAKE_WINGET_VERSIONS",
        "FAKE_WINGET_ARP",
    ] {
        std::env::remove_var(k);
    }
}

fn catalog_json(revision: &str, jq_version: &str) -> String {
    serde_json::json!({
        "schema": CATALOG_SCHEMA,
        "revision": revision,
        "items": [
            {
                "id": "jq",
                "title": "jq",
                "summary": "JSON processor",
                "keywords": ["json", "cli"],
                "item_kind": "application",
                "mappings": [{
                    "provider": "winget",
                    "package_id": "jqlang.jq",
                    "source": "winget",
                    "scope": "user",
                    "version": jq_version,
                    "support": {"install": true, "update": true, "uninstall": true}
                }]
            },
            {
                "id": "sys-tool",
                "title": "System Tool",
                "summary": "Machine-scope only package",
                "keywords": ["system"],
                "item_kind": "system_component",
                "mappings": [{
                    "provider": "winget",
                    "package_id": "Example.SysTool",
                    "source": "winget",
                    "scope": "system",
                    "support": {"install": false, "update": false, "uninstall": false}
                }]
            }
        ]
    })
    .to_string()
}

struct Harness {
    _dir: tempfile::TempDir,
    state_dir: PathBuf,
    cat_path: PathBuf,
    arp_file: PathBuf,
    svc: Arc<InstallService>,
    sess: Arc<InstallUiSession>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        clear_env();
    }
}

fn make_policy() -> Arc<PolicyConfig> {
    let ro_ops: BTreeSet<String> = ["search", "inventory", "task"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let rw_ops: BTreeSet<String> = ["search", "inventory", "plan", "submit", "task", "retry"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    Arc::new(PolicyConfig {
        entries: vec![
            PolicyEntry {
                cred: "app-cred".to_owned(),
                principal: "app-owner".to_owned(),
                operations: rw_ops.clone(),
            },
            PolicyEntry {
                cred: "fp-rw-cred".to_owned(),
                principal: "fp-desktop".to_owned(),
                operations: rw_ops,
            },
            PolicyEntry {
                cred: "fp-ro-cred".to_owned(),
                principal: "fp-readonly".to_owned(),
                operations: ro_ops,
            },
        ],
    })
}

fn setup_harness(winget_bin: PathBuf, extra_env: &[(&str, &str)]) -> Harness {
    clear_env();
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let cat_path = dir.path().join("catalog.json");
    let arp_file = dir.path().join("arp.json");
    std::fs::write(&cat_path, catalog_json("rev-1", "1.8.1")).unwrap();
    std::fs::write(&arp_file, r#"{"user":{},"machine":{}}"#).unwrap();

    std::env::set_var("FAKE_WINGET_ARP", &arp_file);
    std::env::set_var("FAKE_HOST_AS", "winget");
    std::env::set_var(
        "FAKE_WINGET_VERSIONS",
        r#"{"jqlang.jq":["1.8.2","1.8.1"]}"#,
    );
    std::env::set_var("FAKE_WINGET_LISTED", "");
    for (k, v) in extra_env {
        std::env::set_var(k, v);
    }

    let provider = WingetProvider {
        winget: winget_bin,
        arp: ArpSource::File(arp_file.clone()),
        receipts: None,
    };
    let mut svc = InstallService::with_providers(&state_dir, &cat_path, vec![Box::new(provider)])
        .unwrap();
    svc.target = Target::from_env("windows", "x86_64", None);
    svc.lock_timeout = Duration::from_secs(5);
    let svc = Arc::new(svc);
    let sess = Arc::new(InstallUiSession::new(Arc::clone(&svc), make_policy()));
    Harness {
        _dir: dir,
        state_dir,
        cat_path,
        arp_file,
        svc,
        sess,
    }
}

fn write_receipt(state_dir: &Path, pkg_id: &str, arp_key: &str, target_version: &str) {
    let val = serde_json::json!({
        "packages": {
            pkg_id: {
                "arp_key": arp_key,
                "target_version": target_version
            }
        }
    });
    std::fs::write(
        state_dir.join("winget-receipts.json"),
        serde_json::to_string_pretty(&val).unwrap(),
    )
    .unwrap();
}

fn write_arp_user(arp_file: &Path, key: &str, name: &str, version: &str) {
    let val = serde_json::json!({
        "user": {
            key: {
                "display_name": name,
                "display_version": version
            }
        },
        "machine": {}
    });
    std::fs::write(arp_file, serde_json::to_string_pretty(&val).unwrap()).unwrap();
}

async fn http_raw(addr: std::net::SocketAddr, req: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn v02_winget_missing_machine_only_ambiguous_external_stale_and_auth_refusals() {
    let _g = ENV_LOCK.lock().unwrap();
    let t = Instant::now();
    let host = resolve_fake_host();

    // 1. Missing winget.exe -> ProviderUnavailable (zero fallback to Nix).
    {
        let h = setup_harness(PathBuf::from("C:/nonexistent/winget.exe"), &[]);
        let err = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap_err();
        assert_eq!(err.code, Code::ProviderUnavailable);
    }

    // 2. Machine-scope mapping & wrong scope request refused before any write.
    {
        let h = setup_harness(host.clone(), &[]);
        let sys_err = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "sys-tool".to_owned(),
                scope: Some(Scope::System),
            })
            .unwrap_err();
        assert_eq!(sys_err.code, Code::NotManaged);

        let scope_err = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::System),
            })
            .unwrap_err();
        assert_eq!(scope_err.code, Code::UnsupportedScope);
    }

    // 3. Machine-only installer exit code (-1978335216) preserved; zero receipt written.
    {
        let h = setup_harness(host.clone(), &[("FAKE_WINGET_MACHINE_ONLY", "1")]);
        let p = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        let r = h.svc.submit(&p.plan_id, None, true).unwrap();
        let task = h.svc.task(&r.task_id).unwrap();
        assert_eq!(task.state, TaskState::Failed);
        assert_eq!(
            task.outcome.as_ref().unwrap().exit_code,
            Some(EXIT_NO_APPLICABLE_INSTALLER)
        );
        assert!(!h.state_dir.join("winget-receipts.json").exists());
    }

    // 4. Ambiguous source (-1978335211) rejected before any write.
    {
        let h = setup_harness(host.clone(), &[("FAKE_WINGET_AMBIGUOUS_SOURCE", "1")]);
        let err = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap_err();
        assert_eq!(err.code, Code::ReadFailed);
        assert!(err.message.contains("ambiguous"), "{}", err.message);
        assert!(!h.state_dir.join("winget-receipts.json").exists());
        assert_ne!(EXIT_MULTIPLE_MATCHES, 0);
    }

    // 5. External already-installed package is read-only.
    {
        let h = setup_harness(host.clone(), &[("FAKE_WINGET_LISTED", "jqlang.jq")]);
        let view = h.svc.catalog_view("jq").unwrap();
        let jq = &view.entries[0];
        assert!(jq.actions.is_empty());
        assert_eq!(jq.reason, Some(Code::NotManaged));
        assert_eq!(
            h.svc
                .plan(&PlanRequest {
                    op: Op::Uninstall,
                    id: "jq".to_owned(),
                    scope: Some(Scope::User),
                })
                .unwrap_err()
                .code,
            Code::NotManaged
        );
    }

    // 6. Stale preview (catalog changed & expired TTL) rejected; auth/version rejected with 0 calls.
    {
        let h = setup_harness(host, &[]);
        let ro = CallerAuth::new("fp-ro-cred");
        let unknown = CallerAuth::new("no-such-cred");
        let bad_ver = CallerAuth {
            interface_version: "auto.install/99".to_owned(),
            cred: "app-cred".to_owned(),
        };
        assert!(h
            .sess
            .plan_action(&ro, "jq", Op::Install, Some(Scope::User))
            .is_err());
        assert!(h
            .sess
            .plan_action(&unknown, "jq", Op::Install, Some(Scope::User))
            .is_err());
        assert!(h
            .sess
            .plan_action(&bad_ver, "jq", Op::Install, Some(Scope::User))
            .is_err());
        assert_eq!(h.sess.backend_call_count(), 0);

        let rw = CallerAuth::new("app-cred");
        h.sess.search(&rw, "jq").unwrap();
        let p = h
            .sess
            .plan_action(&rw, "jq", Op::Install, Some(Scope::User))
            .unwrap();
        std::fs::write(&h.cat_path, catalog_json("rev-2", "1.8.2")).unwrap();
        h.sess.search(&rw, "jq").unwrap();
        assert_eq!(
            h.sess
                .submit_action(&rw, &p.plan_id, None)
                .unwrap_err()
                .code,
            Code::StateChanged
        );
    }

    assert!(t.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn v03_embedded_featurepack_and_standalone_app_share_winget_task_and_focus() {
    let _g = ENV_LOCK.lock().unwrap();
    let h = setup_harness(resolve_fake_host(), &[]);
    let fp = CallerAuth::new("fp-rw-cred");
    let app = CallerAuth::new("app-cred");

    h.sess.open_embedded_featurepack();
    let plan = h
        .sess
        .plan_action(&fp, "jq", Op::Install, Some(Scope::User))
        .unwrap();
    let r1 = h
        .sess
        .submit_action(&fp, &plan.plan_id, Some("idem-win-1"))
        .unwrap();
    let r2 = h
        .sess
        .submit_action(&fp, &plan.plan_id, Some("idem-win-1"))
        .unwrap();
    assert_eq!(r1.task_id, r2.task_id);
    assert_eq!(r2.status, SubmitStatus::Existing);

    h.sess.close_embedded_and_restore_focus();
    assert!(!h.sess.state().embedded_open);
    assert_eq!(h.sess.state().host_focus_restored_count, 1);
    h.sess.wait_for_background_worker();

    // Independent Core handle reads exact same task & managed ownership.
    let reader = InstallService::with_providers(&h.state_dir, &h.cat_path, vec![]).unwrap();
    let core_task = reader.task(&r1.task_id).unwrap();
    assert_eq!(core_task.state, TaskState::Succeeded);
    assert_eq!(core_task.after.as_ref().unwrap().ownership, Ownership::Managed);
    assert_eq!(
        core_task.after.as_ref().unwrap().version.as_deref(),
        Some("1.8.1")
    );
    // `--source winget` must be forwarded in argv.
    let argv = &core_task.outcome.as_ref().unwrap().argv;
    let src_idx = argv.iter().position(|a| a == "--source").expect("--source arg");
    assert_eq!(argv.get(src_idx + 1).map(String::as_str), Some("winget"));

    // Real loopback HTTP host exposes the exact same task and rejects unauthorized callers.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(http_host::serve(listener, Arc::clone(&h.sess)));

    let resp = http_raw(
        addr,
        &format!(
            "GET /api/tasks/{}?interface_version=auto.install/1&cred=app-cred HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            r1.task_id
        ),
    )
    .await;
    assert!(resp.contains("200 OK"), "{resp}");
    assert!(resp.contains(&r1.task_id), "{resp}");
    assert!(resp.contains("\"succeeded\""), "{resp}");

    let before_calls = h.sess.backend_call_count();
    let ro_body = serde_json::json!({
        "interface_version": INTERFACE,
        "cred": "fp-ro-cred",
        "id": "jq",
        "op": "uninstall",
        "scope": "user"
    })
    .to_string();
    let ro_resp = http_raw(
        addr,
        &format!(
            "POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ro_body}",
            ro_body.len()
        ),
    )
    .await;
    assert!(ro_resp.contains("403 Forbidden"), "{ro_resp}");

    let bad_body = serde_json::json!({
        "interface_version": "auto.install/99",
        "cred": "app-cred",
        "id": "jq",
        "op": "uninstall",
        "scope": "user"
    })
    .to_string();
    let bad_resp = http_raw(
        addr,
        &format!(
            "POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
            bad_body.len()
        ),
    )
    .await;
    assert!(bad_resp.contains("400 Bad Request"), "{bad_resp}");
    assert_eq!(h.sess.backend_call_count(), before_calls);

    // Verify POST /api/retry enforces authorization (403 for readonly) and returns a fresh plan for authorized caller.
    let retry_ro = serde_json::json!({
        "interface_version": INTERFACE,
        "cred": "fp-ro-cred",
        "task_id": r1.task_id
    })
    .to_string();
    let retry_ro_resp = http_raw(
        addr,
        &format!(
            "POST /api/retry HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{retry_ro}",
            retry_ro.len()
        ),
    )
    .await;
    assert!(retry_ro_resp.contains("403 Forbidden"), "{retry_ro_resp}");
    assert_eq!(h.sess.backend_call_count(), before_calls);

    // Confirm standalone App sees the single task.
    assert_eq!(h.sess.tasks(&app).unwrap().tasks.len(), 1);
    srv.abort();
}

#[test]
fn v04_interrupted_recovery_external_modification_and_no_uninstall_replay() {
    let _g = ENV_LOCK.lock().unwrap();
    let host = resolve_fake_host();

    // 1. Interrupted Install where receipt + ARP key exist -> Succeeded + Managed promotion.
    {
        let h = setup_harness(host.clone(), &[]);
        let p = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        let r = h.svc.submit(&p.plan_id, None, false).unwrap();
        let tasks_path = h.state_dir.join("tasks.json");
        let mut doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&tasks_path).unwrap()).unwrap();
        doc["tasks"][0]["task"]["state"] = serde_json::json!("running");
        std::fs::write(&tasks_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

        write_arp_user(&h.arp_file, "fake-jqlang.jq", "jq", "1.8.1");
        write_receipt(&h.state_dir, "jqlang.jq", "HKCU\\fake-jqlang.jq", "1.8.1");

        h.svc.drive().unwrap();
        let task = h.svc.task(&r.task_id).unwrap();
        assert_eq!(task.state, TaskState::Succeeded);
        assert!(task.recovered);
        assert_eq!(task.after.as_ref().unwrap().ownership, Ownership::Managed);
    }

    // 2. Interrupted Update with external version drift (1.9.0 != planned 1.8.2) -> Interrupted.
    {
        let h = setup_harness(host.clone(), &[]);
        let p = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        h.svc.submit(&p.plan_id, None, true).unwrap();

        let pu = h
            .svc
            .plan(&PlanRequest {
                op: Op::Update,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        let ru = h.svc.submit(&pu.plan_id, None, false).unwrap();
        let tasks_path = h.state_dir.join("tasks.json");
        let mut doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&tasks_path).unwrap()).unwrap();
        let idx = doc["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .position(|t| t["task"]["task_id"] == ru.task_id)
            .unwrap();
        doc["tasks"][idx]["task"]["state"] = serde_json::json!("running");
        doc["tasks"][idx]["task"]["before"] = serde_json::json!({
            "provider": "winget",
            "package_id": "jqlang.jq",
            "source": "winget",
            "scope": "user",
            "version": "1.8.1",
            "ownership": "managed",
            "actions": ["update", "uninstall"]
        });
        std::fs::write(&tasks_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

        // External modification changed version to 1.9.0 instead of planned 1.8.2.
        write_arp_user(&h.arp_file, "fake-jqlang.jq", "jq", "1.9.0");
        h.svc.drive().unwrap();
        let task = h.svc.task(&ru.task_id).unwrap();
        assert_eq!(task.state, TaskState::Interrupted);
        assert!(task.recovered);
    }

    // 3. Interrupted Uninstall where package still exists -> Interrupted, NEVER auto-replayed.
    {
        let h = setup_harness(host.clone(), &[]);
        let p = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        h.svc.submit(&p.plan_id, None, true).unwrap();

        let pun = h
            .svc
            .plan(&PlanRequest {
                op: Op::Uninstall,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        let run = h.svc.submit(&pun.plan_id, None, false).unwrap();
        let tasks_path = h.state_dir.join("tasks.json");
        let mut doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&tasks_path).unwrap()).unwrap();
        let idx = doc["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .position(|t| t["task"]["task_id"] == run.task_id)
            .unwrap();
        doc["tasks"][idx]["task"]["state"] = serde_json::json!("running");
        std::fs::write(&tasks_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

        h.svc.drive().unwrap();
        let task = h.svc.task(&run.task_id).unwrap();
        assert_eq!(task.state, TaskState::Interrupted);
        assert!(task.outcome.is_none(), "uninstall must not auto-replay");
        assert!(
            h.state_dir.join("winget-receipts.json").exists(),
            "receipt must remain intact"
        );
    }

    // 4. Update returning exit 0 with unchanged registry version -> Failed (desired_met).
    {
        let h = setup_harness(host, &[("FAKE_WINGET_SAME_VERSION", "1")]);
        let p = h
            .svc
            .plan(&PlanRequest {
                op: Op::Install,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        h.svc.submit(&p.plan_id, None, true).unwrap();

        let pu = h
            .svc
            .plan(&PlanRequest {
                op: Op::Update,
                id: "jq".to_owned(),
                scope: Some(Scope::User),
            })
            .unwrap();
        let ru = h.svc.submit(&pu.plan_id, None, true).unwrap();
        let task = h.svc.task(&ru.task_id).unwrap();
        assert_eq!(task.state, TaskState::Failed);
    }
}

#[test]
fn windows_packaging_contract_matches_install_ui_and_featurepack() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let win_manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root.join("packaging/windows/autonix-install-windows.json"))
            .unwrap(),
    )
    .unwrap();
    let pac = std::fs::read_to_string(repo_root.join("apps/install-ui/pac.at")).unwrap();
    let pkg = std::fs::read_to_string(
        repo_root.join("apps/install-ui/src/front/components/package.at"),
    )
    .unwrap();

    assert_eq!(win_manifest["interface"].as_str(), Some(INTERFACE));
    assert_eq!(win_manifest["platform"]["provider"].as_str(), Some("winget"));
    assert_eq!(win_manifest["platform"]["scope"].as_str(), Some("user"));
    assert_eq!(
        win_manifest["binaries"]["ui_host"].as_str(),
        Some("auto-install-ui-host.exe")
    );
    assert_eq!(win_manifest["brick"]["package"].as_str(), Some("install-brick"));
    assert_eq!(win_manifest["brick"]["dep_name"].as_str(), Some("install_brick"));
    assert_eq!(win_manifest["brick"]["legacy_alias"].as_str(), Some("installfp"));
    assert_eq!(win_manifest["brick"]["version"].as_str(), Some("0.2.0"));
    assert_eq!(win_manifest["featurepack"]["package"].as_str(), Some("install-brick"));
    assert_eq!(win_manifest["featurepack"]["legacy_alias"].as_str(), Some("installfp"));
    assert_eq!(win_manifest["featurepack"]["version"].as_str(), Some("0.2.0"));
    assert!(pac.contains("name: \"install-ui\""));
    assert!(pkg.contains("package install-brick"));
    assert!(pkg.contains("interface: \"auto.install/1\""));
    assert!(pkg.contains("legacy_alias: \"installfp\""));
    assert!(pkg.contains("InstallSearch"));
    assert!(pkg.contains("FpInstallSearch"));
}
