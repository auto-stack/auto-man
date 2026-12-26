//! PLAN-010: Auto Store first-install service and AutoPacs integration suite.
//!
//! The fixture cases run on any host architecture and exercise the real HTTP
//! boundary, authorization gate, blocking isolation, task driver and shared
//! CLI profile. The Windows x64 script modes in `scripts/test-store-host.py`
//! cover the online AutoPacs catalog.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener as StdTcpListener, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use auto_man_install::contract::*;
use auto_man_install::provider::pacs::PacsProvider;
use auto_man_install::provider::{InstallProvider, Observation, Resolution};
use auto_man_install::service::InstallService;
use auto_man_install_ui::{http_host, CallerAuth, InstallUiSession, PolicyConfig, PolicyEntry};
use base64::prelude::*;
use ring::digest::{digest, SHA256};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn current_platform() -> Platform {
    Platform {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        distro: None,
    }
}

fn all_ops() -> BTreeSet<String> {
    ["search", "inventory", "plan", "submit", "task", "retry"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn ops(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn make_policy() -> Arc<PolicyConfig> {
    Arc::new(PolicyConfig {
        entries: vec![
            PolicyEntry {
                cred: "rw-cred".to_owned(),
                principal: "app-owner".to_owned(),
                operations: all_ops(),
            },
            PolicyEntry {
                cred: "ro-cred".to_owned(),
                principal: "fp-readonly".to_owned(),
                operations: ops(&["search", "inventory", "task"]),
            },
            PolicyEntry {
                cred: "retry-only-cred".to_owned(),
                principal: "retry-only".to_owned(),
                operations: ops(&["retry"]),
            },
            PolicyEntry {
                cred: "plan-only-cred".to_owned(),
                principal: "plan-only".to_owned(),
                operations: ops(&["plan"]),
            },
        ],
    })
}

struct Gate {
    entered: AtomicBool,
    released: Mutex<bool>,
    ready: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entered: AtomicBool::new(false),
            released: Mutex::new(false),
            ready: Condvar::new(),
        })
    }

    fn release(&self) {
        let mut released = self.released.lock().unwrap_or_else(|e| e.into_inner());
        *released = true;
        self.ready.notify_all();
    }

    fn block_here(&self) {
        self.entered.store(true, Ordering::SeqCst);
        let mut released = self.released.lock().unwrap_or_else(|e| e.into_inner());
        while !*released {
            released = self.ready.wait(released).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[derive(Default)]
struct Behavior {
    inventory_failures: usize,
    inventory_delay: Option<Duration>,
    block_first_inventory: Option<Arc<Gate>>,
    execute_failures: usize,
    execute_delay: Option<Duration>,
    block_first_execute: Option<Arc<Gate>>,
    availability_failure: bool,
    panic_inventory: bool,
}

struct MockProvider {
    root: PathBuf,
    installed: Arc<Mutex<BTreeMap<String, String>>>,
    behavior: Arc<Mutex<Behavior>>,
}

impl MockProvider {
    fn marker(root: &Path, pkg: &str) -> PathBuf {
        root.join(format!("{pkg}.version"))
    }

    fn entry(&self, mapping: &Mapping, version: Option<String>) -> InstalledEntry {
        InstalledEntry {
            package: ProviderRef {
                provider: mapping.provider.clone(),
                package_id: mapping.package_id.clone(),
                source: mapping.source.clone(),
                scope: mapping.scope,
            },
            catalog_id: Some(mapping.package_id.clone()),
            version,
            previous_version: None,
            display_name: Some(mapping.package_id.clone()),
            install_path: Some(self.root.join(&mapping.package_id)),
            ownership: Ownership::Managed,
            actions: mapping.support.actions(),
        }
    }
}

impl InstallProvider for MockProvider {
    fn id(&self) -> &'static str {
        "mock"
    }

    fn availability(&self) -> Result<()> {
        if self
            .behavior
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .availability_failure
        {
            return Err(InstallError::new(
                Code::ProviderUnavailable,
                "simulated provider disappearance",
            ));
        }
        Ok(())
    }

    fn inventory(&self) -> Result<Vec<InstalledEntry>> {
        let (fail, delay, gate, panic_now) = {
            let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
            let fail = b.inventory_failures > 0;
            if fail {
                b.inventory_failures -= 1;
            }
            (
                fail,
                b.inventory_delay,
                b.block_first_inventory.take(),
                b.panic_inventory,
            )
        };
        if panic_now {
            panic!("simulated provider panic inside the blocking worker");
        }
        if let Some(gate) = gate {
            gate.block_here();
        }
        if let Some(delay) = delay {
            std::thread::sleep(delay);
        }
        if fail {
            return Err(InstallError::new(
                Code::ReadFailed,
                "simulated catalog network failure",
            ));
        }
        let installed = self.installed.lock().unwrap_or_else(|e| e.into_inner());
        Ok(installed
            .iter()
            .map(|(pkg, version)| {
                self.entry(
                    &Mapping {
                        provider: "mock".to_owned(),
                        package_id: pkg.clone(),
                        source: None,
                        scope: Scope::User,
                        platform: Some(current_platform()),
                        support: Support {
                            install: true,
                            update: true,
                            uninstall: true,
                        },
                        version: None,
                    },
                    Some(version.clone()),
                )
            })
            .collect())
    }

    fn observe(&self, mapping: &Mapping) -> Result<Observation> {
        let installed = self
            .installed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&mapping.package_id)
            .cloned();
        let state_token = format!("version={installed:?}");
        Ok(Observation {
            state_token,
            installed: installed.map(|version| self.entry(mapping, Some(version))),
        })
    }

    fn resolve(&self, _op: Op, mapping: &Mapping, _observed: &Observation) -> Result<Resolution> {
        Ok(Resolution {
            target_version: mapping.version.clone().or_else(|| Some("1.0.0".to_owned())),
            estimated_download_bytes: Some(42),
            requires_elevation: false,
            install_path: Some(self.root.join(&mapping.package_id)),
            detail: json!({}),
        })
    }

    fn execute(&self, task: &Task, resolution: &Resolution) -> Result<ProcessOutcome> {
        let (fail, delay, gate) = {
            let mut b = self.behavior.lock().unwrap_or_else(|e| e.into_inner());
            let fail = b.execute_failures > 0;
            if fail {
                b.execute_failures -= 1;
            }
            (fail, b.execute_delay, b.block_first_execute.take())
        };
        if let Some(gate) = gate {
            gate.block_here();
        }
        if let Some(delay) = delay {
            std::thread::sleep(delay);
        }
        if fail {
            return Err(InstallError::new(
                Code::ProviderFailed,
                "simulated provider write failure",
            ));
        }
        let pkg = &task.target.package_id;
        match task.op {
            Op::Install | Op::Update => {
                let version = resolution
                    .target_version
                    .clone()
                    .unwrap_or_else(|| "1.0.0".to_owned());
                std::fs::write(Self::marker(&self.root, pkg), &version).unwrap();
                self.installed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(pkg.clone(), version);
            }
            Op::Uninstall => {
                let _ = std::fs::remove_file(Self::marker(&self.root, pkg));
                self.installed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(pkg);
            }
        }
        Ok(ProcessOutcome {
            program: "mock".to_owned(),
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

struct Harness {
    _dir: tempfile::TempDir,
    cat_path: PathBuf,
    root: PathBuf,
    svc: Arc<InstallService>,
    sess: Arc<InstallUiSession>,
    behavior: Arc<Mutex<Behavior>>,
    installed: Arc<Mutex<BTreeMap<String, String>>>,
}

fn item(id: &str, title: &str, summary: &str, keywords: &[&str]) -> CatalogItem {
    CatalogItem {
        id: id.to_owned(),
        title: title.to_owned(),
        title_zh: None,
        summary: summary.to_owned(),
        icon: None,
        category: None,
        release_notes: None,
        keywords: keywords.iter().map(|s| (*s).to_owned()).collect(),
        item_kind: ItemKind::Application,
        mappings: vec![Mapping {
            provider: "mock".to_owned(),
            package_id: id.to_owned(),
            source: Some("mock-source".to_owned()),
            scope: Scope::User,
            platform: Some(current_platform()),
            support: Support {
                install: true,
                update: true,
                uninstall: true,
            },
            version: Some("1.0.0".to_owned()),
        }],
    }
}

fn write_catalog(path: &Path, revision: &str, version: &str) {
    let mut items = vec![
        item("zh-note", "中文 编辑器", "中文编辑示例", &["中文 编辑器", "editor"]),
        item("cpp-tool", "C++ Tool", "C++ compiler helper", &["C++"]),
        item("sample-note", "Sample Note", "用户级隔离样本", &["笔记", "notes"]),
        item("sample-note", "Sample Note", "用户级隔离样本", &["笔记", "notes"]),
        item("alpha", "Alpha", "first fixture", &["alpha"]),
        item("beta", "Beta", "second fixture", &["beta"]),
        item("retry-app", "Retry App", "retry fixture", &["retry"]),
    ];
    let mut dedup: BTreeMap<String, CatalogItem> = BTreeMap::new();
    for entry in items.drain(..) {
        dedup.entry(entry.id.clone()).or_insert(entry);
    }
    for entry in dedup.values_mut() {
        if let Some(mapping) = entry.mappings.first_mut() {
            mapping.version = Some(version.to_owned());
        }
    }
    let catalog = Catalog {
        schema: CATALOG_SCHEMA.to_owned(),
        revision: revision.to_owned(),
        items: dedup.into_values().collect(),
    };
    std::fs::write(path, serde_json::to_string_pretty(&catalog).unwrap()).unwrap();
}

fn setup_with(policy: Arc<PolicyConfig>, behavior: Behavior, revision: &str, version: &str) -> Harness {
    setup_with_ttl(policy, behavior, revision, version, PLAN_TTL_MS)
}

fn setup_with_ttl(
    policy: Arc<PolicyConfig>,
    behavior: Behavior,
    revision: &str,
    version: &str,
    ttl_ms: u64,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let cat_path = dir.path().join("catalog.json");
    let root = dir.path().join("pkgs");
    std::fs::create_dir_all(&root).unwrap();
    write_catalog(&cat_path, revision, version);
    let installed = Arc::new(Mutex::new(BTreeMap::new()));
    let behavior = Arc::new(Mutex::new(behavior));
    let provider = MockProvider {
        root: root.clone(),
        installed: Arc::clone(&installed),
        behavior: Arc::clone(&behavior),
    };
    let mut svc =
        InstallService::with_providers(&state_dir, &cat_path, vec![Box::new(provider)]).unwrap();
    svc.plan_ttl_ms = ttl_ms;
    let svc = Arc::new(svc);
    let sess = Arc::new(InstallUiSession::new(Arc::clone(&svc), policy));
    Harness {
        _dir: dir,
        cat_path,
        root,
        svc,
        sess,
        behavior,
        installed,
    }
}

fn setup() -> Harness {
    setup_with(make_policy(), Behavior::default(), "rev-1", "1.0.0")
}

async fn start_server(sess: Arc<InstallUiSession>) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = http_host::serve(listener, sess).await;
    });
    (addr, task)
}

async fn http_raw(addr: SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request).await.unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

async fn http_fragmented(addr: SocketAddr, chunks: &[&[u8]]) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    for chunk in chunks {
        stream.write_all(chunk).await.unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

async fn http_half_close(addr: SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request).await.unwrap();
    stream.flush().await.unwrap();
    stream.shutdown().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

fn parse_response(raw: &str) -> (u16, Value) {
    let (head, body) = raw.split_once("\r\n\r\n").expect("complete HTTP response");
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn get_request(target: &str, authorization: Option<&str>) -> Vec<u8> {
    let auth = authorization
        .map(|value| format!("Authorization: {value}\r\n"))
        .unwrap_or_default();
    format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}\r\n").into_bytes()
}

fn post_request(path: &str, body: &str) -> Vec<u8> {
    format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

async fn wait_task_done(addr: SocketAddr, task_id: &str, cred: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let req = get_request(
            &format!("/api/tasks/{task_id}?interface_version=auto.install%2F1"),
            Some(&format!("Bearer {cred}")),
        );
        let (status, body) = parse_response(&http_raw(addr, &req).await);
        if status == 200 && body["state"].as_str().is_some_and(|s| {
            matches!(s, "succeeded" | "failed" | "interrupted")
        }) {
            return body;
        }
        assert!(Instant::now() < deadline, "task {task_id} did not finish: {body}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------------------
// V-01: real host process, non-default port, header auth and legacy GET.
// ---------------------------------------------------------------------------

struct HostProcess {
    child: Child,
    port: u16,
    log_path: PathBuf,
}

impl HostProcess {
    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for HostProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

fn free_port() -> u16 {
    let listener = StdTcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn spawn_host_binary(
    host: &Path,
    state_dir: &Path,
    port: &str,
    catalog: &Path,
    policy: &Path,
    provider: &str,
    log_path: &Path,
    extra: &[(&str, &str)],
) -> HostProcess {
    let log = std::fs::File::create(log_path).unwrap();
    let err_log = log.try_clone().unwrap();
    let mut cmd = Command::new(host);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err_log))
        .env("AUTO_INSTALL_STATE_DIR", state_dir)
        .env("AUTO_INSTALL_CATALOG", catalog)
        .env("AUTO_INSTALL_POLICY", policy)
        .env("AUTO_INSTALL_PORT", port)
        .env("AUTO_INSTALL_PROVIDER", provider)
        .env("LOCALAPPDATA", state_dir.join("localappdata"))
        .env("XDG_STATE_HOME", state_dir.join("xdg-state"))
        .env_remove("AUTO_PACS_PREVIEW")
        .env_remove("AUTO_INSTALL_NIX_BIN")
        .env_remove("AUTO_INSTALL_NIX_PROFILE")
        .env_remove("AUTO_INSTALL_WINGET_ARP_FILE")
        .env_remove("FAKE_HOST_AS")
        .env_remove("FAKE_HOST_FAIL")
        .env_remove("FAKE_HOST_GARBAGE")
        .env_remove("FAKE_HOST_COMMIT_THEN_FAIL")
        .env_remove("FAKE_HOST_V3");
    for (key, value) in extra {
        cmd.env(key, value);
    }
    let child = cmd.spawn().expect("spawn auto-install-ui-host");
    HostProcess {
        child,
        port: port.parse().unwrap_or(0),
        log_path: log_path.to_path_buf(),
    }
}

fn blocking_http(port: u16, request: &[u8]) -> std::result::Result<String, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = StdTcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|e| format!("connect {addr}: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream.write_all(request).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn wait_host_ready(host: &mut HostProcess) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    let health = b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
    loop {
        if let Ok(Some(status)) = host.child.try_wait() {
            let log = std::fs::read_to_string(&host.log_path).unwrap_or_default();
            panic!("host exited before health (`{status}`):\n{log}");
        }
        if let Ok(raw) = blocking_http(host.port, health) {
            let (status, body) = parse_response(&raw);
            if status == 200 {
                return body;
            }
        }
        assert!(Instant::now() < deadline, "host did not answer health");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn v01_trusted_launcher_non_default_port_and_header_auth() {
    let t = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let catalog = dir.path().join("catalog.json");
    std::fs::write(
        &catalog,
        r#"{"schema":"auto-install-catalog/1","revision":"empty-v01","items":[]}"#,
    )
    .unwrap();
    let policy = state.join("policy.json");
    std::fs::write(
        &policy,
        serde_json::to_vec(make_policy().as_ref()).unwrap(),
    )
    .unwrap();

    let host = PathBuf::from(env!("CARGO_BIN_EXE_auto-install-ui-host"));
    let mut port = free_port();
    while port == 17851 {
        port = free_port();
    }
    let mut host_proc = spawn_host_binary(
        &host,
        &state,
        &port.to_string(),
        &catalog,
        &policy,
        "__none__",
        &dir.path().join("host-v01.log"),
        &[],
    );
    let health = wait_host_ready(&mut host_proc);
    assert_eq!(health["interface"], INTERFACE);
    assert_eq!(health["schema_version"], SCHEMA_VERSION);
    assert_eq!(health["status"], "ok");
    assert_ne!(port, 17851);

    // New Store client: Authorization Bearer plus interface_version in query.
    let new_get = get_request(
        "/api/catalog?interface_version=auto.install%2F1&q=",
        Some("Bearer rw-cred"),
    );
    let (status, body) = parse_response(&blocking_http(port, &new_get).unwrap());
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["catalog_revision"], "empty-v01");
    assert_eq!(body["entries"], json!([]));

    // Legacy front end keeps cred in the query string.
    let old_get = get_request(
        "/api/catalog?interface_version=auto.install/1&cred=rw-cred&q=",
        None,
    );
    let (status, body) = parse_response(&blocking_http(port, &old_get).unwrap());
    assert_eq!(status, 200, "{body}");

    // Conflicting credential sources and bad versions are refused.
    let conflict = get_request(
        "/api/catalog?interface_version=auto.install%2F1&cred=ro-cred",
        Some("Bearer rw-cred"),
    );
    let (status, _) = parse_response(&blocking_http(port, &conflict).unwrap());
    assert_eq!(status, 400);
    let bad_version = get_request(
        "/api/catalog?interface_version=auto.install%2F99&q=",
        Some("Bearer rw-cred"),
    );
    let (status, _) = parse_response(&blocking_http(port, &bad_version).unwrap());
    assert_eq!(status, 400);

    // Invalid port override fails closed instead of falling back to 17851.
    let mut bad_port = spawn_host_binary(
        &host,
        &state,
        "not-a-port",
        &catalog,
        &policy,
        "__none__",
        &dir.path().join("host-bad-port.log"),
        &[],
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let exit = loop {
        if let Ok(Some(status)) = bad_port.child.try_wait() {
            break status;
        }
        assert!(Instant::now() < deadline, "invalid port host did not exit");
        std::thread::sleep(Duration::from_millis(15));
    };
    assert!(!exit.success());
    let bad_log = std::fs::read_to_string(&bad_port.log_path).unwrap_or_default();
    assert!(bad_log.contains("AUTO_INSTALL_PORT"), "{bad_log}");

    // Occupied port: the new host exits with a bind failure and the listener
    // never receives a connection or credential.
    let occupied = StdTcpListener::bind(("127.0.0.1", 0)).unwrap();
    occupied.set_nonblocking(true).unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();
    let mut blocked_host = spawn_host_binary(
        &host,
        &state,
        &occupied_port.to_string(),
        &catalog,
        &policy,
        "__none__",
        &dir.path().join("host-occupied.log"),
        &[],
    );
    let exit = {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(Some(status)) = blocked_host.child.try_wait() {
                break status;
            }
            assert!(Instant::now() < deadline, "occupied-port host did not exit");
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    assert!(!exit.success());
    match occupied.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("occupied listener received an unexpected connection: {other:?}"),
    }

    assert!(t.elapsed() < Duration::from_secs(10));
}

// ---------------------------------------------------------------------------
// V-02: fragmented UTF-8 requests, query decoding, auth refusals and late
// response handling.
// ---------------------------------------------------------------------------

fn auth_get(target: &str, cred: &str) -> Vec<u8> {
    get_request(target, Some(&format!("Bearer {cred}")))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v02_fragmented_requests_query_decoding_and_auth_refusals() {
    let t = Instant::now();
    let h = setup();
    let (addr, server) = start_server(Arc::clone(&h.sess)).await;

    // Split the GET request inside the multibyte Chinese character.
    let request = format!(
        "GET /api/catalog?interface_version=auto.install%2F1&q=中文+编辑器 HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer rw-cred\r\n\r\n"
    );
    let bytes = request.as_bytes();
    let chinese = find_subslice(bytes, "中".as_bytes()).unwrap();
    let header_end = find_subslice(bytes, b"\r\n\r\n").unwrap() + 4;
    let chunks = vec![
        &bytes[..14],
        &bytes[14..chinese + 1],
        &bytes[chinese + 1..header_end],
        &bytes[header_end..],
    ];
    let (status, body) = parse_response(&http_fragmented(addr, &chunks).await);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["query"], "中文 编辑器");
    assert!(body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == "zh-note"));

    // `%2B` is a literal plus, `%20` is a space, and decoding happens once.
    for (query, expected_query, expected_id) in [
        ("q=C%2B%2B", "C++", Some("cpp-tool")),
        ("q=C%20%2B%2B", "C ++", Some("cpp-tool")),
        ("q=%E4%B8%AD%E6%96%87%20%E7%BC%96%E8%BE%91%E5%99%A8", "中文 编辑器", Some("zh-note")),
        ("q=%E4%B8%8D%E5%AD%98%E5%9C%A8", "不存在", None),
    ] {
        let req = auth_get(
            &format!("/api/catalog?interface_version=auto.install%2F1&{query}"),
            "rw-cred",
        );
        let (status, body) = parse_response(&http_raw(addr, &req).await);
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["query"], expected_query);
        let entries = body["entries"].as_array().unwrap();
        match expected_id {
            Some(id) => assert!(entries.iter().any(|e| e["id"] == id), "{body}"),
            None => assert!(entries.is_empty(), "{body}"),
        }
    }

    // JSON body split inside a multibyte character reaches serde intact.
    let body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "id": "不存在",
        "op": "install",
        "scope": "user"
    })
    .to_string();
    let post = post_request("/api/plan", &body);
    let chinese = find_subslice(&post, "不存在".as_bytes()).unwrap();
    let chunks = vec![&post[..post.len() - body.len() + 7], &post[post.len() - body.len() + 7..chinese + 1], &post[chinese + 1..]];
    let (status, parsed) = parse_response(&http_fragmented(addr, &chunks).await);
    assert_eq!(status, 404, "{parsed}");
    assert_eq!(parsed["code"], "unknown_id");

    // Malformed encodings, truncation, length mismatch and size boundaries
    // never reach plan/submit.
    let calls_before = h.sess.backend_call_count();
    let invalid_utf8_query = get_request(
        "/api/catalog?interface_version=auto.install/1&cred=rw-cred&q=%FF",
        None,
    );
    let (status, body) = parse_response(&http_raw(addr, &invalid_utf8_query).await);
    assert_eq!(status, 400, "{body}");
    let bad_percent = get_request(
        "/api/catalog?interface_version=auto.install/1&cred=rw-cred&q=%ZZ",
        None,
    );
    let (status, body) = parse_response(&http_raw(addr, &bad_percent).await);
    assert_eq!(status, 400, "{body}");
    let duplicate_q = get_request(
        "/api/catalog?interface_version=auto.install/1&cred=rw-cred&q=a&q=b",
        None,
    );
    let (status, body) = parse_response(&http_raw(addr, &duplicate_q).await);
    assert_eq!(status, 400, "{body}");

    // Truncated body: declare 10 bytes, send 3 and close.
    let truncated = b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"i";
    let raw = http_half_close(addr, truncated).await;
    assert!(raw.contains("400 Bad Request"), "{raw}");
    let truncated_head = b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\n";
    let raw = http_half_close(addr, truncated_head).await;
    assert!(raw.contains("400 Bad Request"), "{raw}");

    // Body longer than declared Content-Length.
    let extra = b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\nabc";
    let raw = http_fragmented(addr, &[extra]).await;
    assert!(raw.contains("400 Bad Request"), "{raw}");

    // Invalid UTF-8 JSON bytes.
    let invalid_body = b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\xff\xfe";
    let raw = http_fragmented(addr, &[invalid_body]).await;
    assert!(raw.contains("400 Bad Request"), "{raw}");

    // Body exactly at the implemented boundary is accepted; one byte over is
    // refused before reading.
    let mut padded = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "id": "sample-note",
        "op": "install",
        "scope": "user"
    })
    .to_string();
    padded.push_str(&" ".repeat(http_host::MAX_BODY_BYTES - padded.len()));
    let (status, plan) = parse_response(&http_raw(addr, &post_request("/api/plan", &padded)).await);
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["id"], "sample-note");
    let over = format!(
        "POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        http_host::MAX_BODY_BYTES + 1
    );
    let raw = http_fragmented(addr, &[over.as_bytes()]).await;
    assert!(raw.contains("400 Bad Request"), "{raw}");
    let oversized_header = format!(
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pad: {}\r\n\r\n",
        "a".repeat(http_host::MAX_HEADER_BYTES)
    );
    let raw = http_fragmented(addr, &[oversized_header.as_bytes()]).await;
    assert!(raw.contains("400 Bad Request"), "{raw}");
    assert_eq!(
        h.sess.backend_call_count(),
        calls_before + 1,
        "only the one valid boundary plan may reach the backend"
    );

    // Authorization negatives must not increase backend_call_count.
    let before = h.sess.backend_call_count();
    let ro_plan = post_request(
        "/api/plan",
        &json!({
            "interface_version": INTERFACE,
            "cred": "ro-cred",
            "id": "sample-note",
            "op": "install",
            "scope": "user"
        })
        .to_string(),
    );
    let (status, body) = parse_response(&http_raw(addr, &ro_plan).await);
    assert_eq!(status, 403, "{body}");
    let bad_version = post_request(
        "/api/plan",
        &json!({
            "interface_version": "auto.install/99",
            "cred": "rw-cred",
            "id": "sample-note",
            "op": "install",
            "scope": "user"
        })
        .to_string(),
    );
    let (status, body) = parse_response(&http_raw(addr, &bad_version).await);
    assert_eq!(status, 400, "{body}");
    let conflict = get_request(
        "/api/catalog?interface_version=auto.install%2F1&cred=ro-cred",
        Some("Bearer rw-cred"),
    );
    let (status, body) = parse_response(&http_raw(addr, &conflict).await);
    assert_eq!(status, 400, "{body}");
    let retry_only = post_request(
        "/api/retry",
        &json!({
            "interface_version": INTERFACE,
            "cred": "retry-only-cred",
            "task_id": "job_missing"
        })
        .to_string(),
    );
    let (status, body) = parse_response(&http_raw(addr, &retry_only).await);
    assert_eq!(status, 403, "{body}");
    let plan_only = post_request(
        "/api/retry",
        &json!({
            "interface_version": INTERFACE,
            "cred": "plan-only-cred",
            "task_id": "job_missing"
        })
        .to_string(),
    );
    let (status, body) = parse_response(&http_raw(addr, &plan_only).await);
    assert_eq!(status, 403, "{body}");
    assert_eq!(
        h.sess.backend_call_count(),
        before,
        "unauthorized calls must not touch the backend"
    );
    // The only plan created is the valid boundary plan; no task was submitted.
    assert!(h.svc.tasks().unwrap().tasks.is_empty());

    // Late response: the first search is held inside the provider; the second
    // completes first, then the first finishes with an older revision.
    let gate = Gate::new();
    h.behavior.lock().unwrap().block_first_inventory = Some(Arc::clone(&gate));
    let first = tokio::spawn({
        let addr = addr;
        let req = auth_get(
            "/api/catalog?interface_version=auto.install%2F1&q=%E4%B8%AD%E6%96%87%20%E7%BC%96%E8%BE%91%E5%99%A8",
            "rw-cred",
        );
        async move { parse_response(&http_raw(addr, &req).await) }
    });
    let wait_deadline = Instant::now() + Duration::from_secs(2);
    while !gate.entered.load(Ordering::SeqCst) {
        assert!(Instant::now() < wait_deadline, "first search never entered provider");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let second_req = auth_get(
        "/api/catalog?interface_version=auto.install%2F1&q=C%2B%2B",
        "rw-cred",
    );
    let (status, body) = parse_response(&http_raw(addr, &second_req).await);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["query"], "C++");
    gate.release();
    let (status, first_body) = first.await.unwrap();
    assert_eq!(status, 200, "{first_body}");
    assert_eq!(first_body["query"], "中文 编辑器");
    assert_eq!(
        h.sess.state().selected_id.as_deref(),
        Some("cpp-tool"),
        "late older response must not overwrite the newer selection"
    );

    server.abort();
    assert!(t.elapsed() < Duration::from_secs(10));
}

// ---------------------------------------------------------------------------
// V-04: sync isolation, failure propagation/recovery and signed fixture gates.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v04_slow_request_does_not_block_health_and_failure_recovers() {
    let t = Instant::now();
    let h = setup_with(
        make_policy(),
        Behavior {
            inventory_delay: Some(Duration::from_millis(600)),
            inventory_failures: 1,
            ..Behavior::default()
        },
        "rev-slow",
        "1.0.0",
    );
    let (addr, server) = start_server(Arc::clone(&h.sess)).await;

    // A failing catalog read returns a structured error, never an empty list.
    let catalog_req = auth_get(
        "/api/catalog?interface_version=auto.install%2F1&q=sample",
        "rw-cred",
    );
    let (status, body) = parse_response(&http_raw(addr, &catalog_req).await);
    assert_eq!(status, 500, "{body}");
    assert_eq!(body["code"], "read_failed");
    assert_eq!(body["message"], "simulated catalog network failure");

    // Now the provider succeeds, but slowly. Health must still answer while the
    // slow blocking catalog request is in flight.
    let slow = tokio::spawn({
        let addr = addr;
        let req = auth_get(
            "/api/catalog?interface_version=auto.install%2F1&q=sample",
            "rw-cred",
        );
        async move { parse_response(&http_raw(addr, &req).await) }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    let health_started = Instant::now();
    let health = http_raw(addr, b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    let health_elapsed = health_started.elapsed();
    let (status, body) = parse_response(&health);
    assert_eq!(status, 200, "{body}");
    assert!(
        health_elapsed < Duration::from_millis(400),
        "health waited behind the slow catalog call: {health_elapsed:?}"
    );
    let (status, body) = slow.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert!(body["entries"].as_array().unwrap().iter().any(|e| e["id"] == "sample-note"));

    // Fault cleared: the same host succeeds again.
    let (status, body) = parse_response(&http_raw(addr, &catalog_req).await);
    assert_eq!(status, 200, "{body}");

    // A panicked blocking worker becomes a bounded structured error and the
    // async host keeps serving; clearing the fault recovers.
    h.behavior.lock().unwrap().panic_inventory = true;
    let (status, body) = parse_response(&http_raw(addr, &catalog_req).await);
    assert_eq!(status, 500, "{body}");
    assert_eq!(body["code"], "provider_failed");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("`search` worker failed"));
    let health = http_raw(addr, b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert_eq!(parse_response(&health).0, 200);
    h.behavior.lock().unwrap().panic_inventory = false;
    let (status, body) = parse_response(&http_raw(addr, &catalog_req).await);
    assert_eq!(status, 200, "{body}");

    server.abort();
    assert!(t.elapsed() < Duration::from_secs(10));
}

const SIGNED_KEY_ID: &str = "plan010-test-key";

fn signed_envelope(payload: &Value, seed: [u8; 32]) -> Value {
    let bytes = serde_json::to_vec(payload).unwrap();
    let signer = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    let signature = signer.sign(&bytes);
    json!({
        "schema": "auto-pacs-index-envelope/1",
        "key_id": SIGNED_KEY_ID,
        "payload_b64": BASE64_STANDARD.encode(&bytes),
        "signature_b64": BASE64_STANDARD.encode(signature.as_ref()),
    })
}

fn public_key_b64(seed: [u8; 32]) -> String {
    let signer = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    BASE64_STANDARD.encode(signer.public_key().as_ref())
}

fn fixture_artifact(id: &str, title: &str, summary: &str) -> Value {
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    json!({
        "id": id,
        "title": title,
        "summary": summary,
        "version": "0.1.0",
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "source_commit": commit,
        "url": format!("https://github.com/auto-stack/{id}/releases/download/v0.1.0/{id}-0.1.0.zip"),
        "bytes": 42,
        "sha256": sha256,
        "archive": "zip",
        "manifest_path": "payload/resources/release-manifest.json",
        "entrypoint": format!("payload/{id}.exe"),
        "runtime_requirements": []
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v04_signed_fixture_queries_and_bad_signature_expiry_rejection() {
    let t = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let catalog_path = dir.path().join("catalog.json");
    std::fs::write(
        &catalog_path,
        r#"{"schema":"auto-install-catalog/1","revision":"host-empty","items":[]}"#,
    )
    .unwrap();
    let fixture_path = dir.path().join("index.json");
    let seed = [77u8; 32];
    let valid_payload = json!({
        "schema": "auto-pacs-index/1",
        "channel": "stable",
        "sequence": 1,
        "expires_at": "2030-01-01T00:00:00Z",
        "artifacts": [
            fixture_artifact("zh-editor", "中文 编辑器", "中文编辑示例"),
            fixture_artifact("cpp-tool", "C++ Tool", "C++ compiler helper")
        ]
    });
    let valid = signed_envelope(&valid_payload, seed);
    std::fs::write(&fixture_path, serde_json::to_vec(&valid).unwrap()).unwrap();
    std::fs::write(
        state.join("pacs-trust.json"),
        serde_json::to_vec(&json!({
            "key_id": SIGNED_KEY_ID,
            "public_key_b64": public_key_b64(seed),
            "fixture_index": fixture_path,
        }))
        .unwrap(),
    )
    .unwrap();

    let svc = Arc::new(
        InstallService::with_providers(
            &state,
            &catalog_path,
            vec![Box::new(PacsProvider::default())],
        )
        .unwrap(),
    );
    let sess = Arc::new(InstallUiSession::new(svc.clone(), make_policy()));
    let (addr, server) = start_server(Arc::clone(&sess)).await;

    let query_zh = auth_get(
        "/api/catalog?interface_version=auto.install%2F1&q=%E4%B8%AD%E6%96%87%20%E7%BC%96%E8%BE%91%E5%99%A8",
        "rw-cred",
    );
    let (status, body) = parse_response(&http_raw(addr, &query_zh).await);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["query"], "中文 编辑器");
    assert!(body["catalog_revision"].as_str().unwrap().contains("pacs-stable"));
    let zh_entry = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "zh-editor")
        .unwrap();
    assert_eq!(zh_entry["title"], "中文 编辑器");
    assert_eq!(zh_entry["mapping"]["provider"], "auto-pacs");
    assert_eq!(zh_entry["mapping"]["package_id"], "zh-editor");
    assert_eq!(zh_entry["mapping"]["version"], "0.1.0");
    if cfg!(any(
        all(windows, target_arch = "x86_64"),
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )) {
        assert_eq!(zh_entry["availability"], "supported");
        assert_eq!(zh_entry["actions"], json!(["install"]));
    } else {
        assert_eq!(zh_entry["availability"], "unsupported");
        assert_eq!(zh_entry["reason"], "platform_unsupported");
    }
    let query_cpp = auth_get(
        "/api/catalog?interface_version=auto.install%2F1&q=C%2B%2B",
        "rw-cred",
    );
    let (status, body) = parse_response(&http_raw(addr, &query_cpp).await);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["query"], "C++");
    assert!(body["entries"].as_array().unwrap().iter().any(|e| e["id"] == "cpp-tool"));
    let query_zero = auth_get(
        "/api/catalog?interface_version=auto.install%2F1&q=%E4%B8%8D%E5%AD%98%E5%9C%A8",
        "rw-cred",
    );
    let (status, body) = parse_response(&http_raw(addr, &query_zero).await);
    assert_eq!(status, 200, "{body}");
    assert!(body["entries"].as_array().unwrap().is_empty());

    // Corrupted signature signed by a different key: full rejection.
    let bad = signed_envelope(&valid_payload, [88u8; 32]);
    std::fs::write(&fixture_path, serde_json::to_vec(&bad).unwrap()).unwrap();
    let (status, body) = parse_response(&http_raw(addr, &query_zh).await);
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "invalid_schema");
    assert!(body["message"].as_str().unwrap().contains("signature"));

    // Expired payload signed with the configured key: full rejection.
    let mut expired_payload = valid_payload.clone();
    expired_payload["expires_at"] = json!("2020-01-01T00:00:00Z");
    let expired = signed_envelope(&expired_payload, seed);
    std::fs::write(&fixture_path, serde_json::to_vec(&expired).unwrap()).unwrap();
    let (status, body) = parse_response(&http_raw(addr, &query_zh).await);
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "invalid_schema");
    assert!(body["message"].as_str().unwrap().contains("expiry"));

    // Restoring the good fixture recovers the same host; no task was created.
    std::fs::write(&fixture_path, serde_json::to_vec(&valid).unwrap()).unwrap();
    let (status, body) = parse_response(&http_raw(addr, &query_zh).await);
    assert_eq!(status, 200, "{body}");
    assert!(svc.tasks().unwrap().tasks.is_empty());
    assert!(sess.inventory(&CallerAuth::new("rw-cred")).unwrap().entries.is_empty());

    server.abort();
    assert!(t.elapsed() < Duration::from_secs(10));
}

fn sha256_hex(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Offline signed catalog + independent ZIP install through the production
/// AutoPacs provider path (download fixture, SHA-256/length check, archive
/// manifest verification, activation and read-back). Runs without a network.
#[test]
fn v05_offline_signed_zip_fixture_installs_and_reads_back() {
    let t = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("state");
    let archives = dir.path().join("archives");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&archives).unwrap();
    let id = "auto-scape";
    let version = "0.1.0";
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let exe_bytes = b"MZ plan010 fixture entrypoint".to_vec();
    let exe_sha = sha256_hex(&exe_bytes);
    let manifest = serde_json::to_vec(&json!({
        "app": id,
        "version": version,
        "source_revision": commit,
        "files": [{
            "path": format!("{id}.exe"),
            "bytes": exe_bytes.len(),
            "sha256": exe_sha,
        }]
    }))
    .unwrap();
    let zip_path = archives.join(format!("{id}-{version}.zip"));
    {
        let file = File::create(&zip_path).unwrap();
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        writer.start_file(format!("payload/{id}.exe"), options).unwrap();
        writer.write_all(&exe_bytes).unwrap();
        writer
            .start_file("payload/resources/release-manifest.json", options)
            .unwrap();
        writer.write_all(&manifest).unwrap();
        writer.finish().unwrap();
    }
    let zip_bytes = std::fs::read(&zip_path).unwrap();
    let payload = serde_json::to_vec(&json!({
        "schema": "auto-pacs-index/1",
        "channel": "stable",
        "sequence": 1,
        "expires_at": "2030-01-01T00:00:00Z",
        "artifacts": [{
            "id": id,
            "title": "AutoScape",
            "summary": "offline fixture",
            "version": version,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "source_commit": commit,
            "url": format!("https://github.com/auto-stack/{id}/releases/download/v{version}/{id}-{version}.zip"),
            "bytes": zip_bytes.len(),
            "sha256": sha256_hex(&zip_bytes),
            "archive": "zip",
            "manifest_path": "payload/resources/release-manifest.json",
            "entrypoint": format!("payload/{id}.exe"),
            "runtime_requirements": []
        }]
    }))
    .unwrap();
    let seed = [55u8; 32];
    let signer = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    let envelope = serde_json::to_vec(&json!({
        "schema": "auto-pacs-index-envelope/1",
        "key_id": SIGNED_KEY_ID,
        "payload_b64": BASE64_STANDARD.encode(&payload),
        "signature_b64": BASE64_STANDARD.encode(signer.sign(&payload).as_ref()),
    }))
    .unwrap();
    let index_path = dir.path().join("index.json");
    std::fs::write(&index_path, envelope).unwrap();
    std::fs::write(
        profile.join("pacs-trust.json"),
        serde_json::to_vec(&json!({
            "key_id": SIGNED_KEY_ID,
            "public_key_b64": public_key_b64(seed),
            "fixture_index": index_path,
            "fixture_archives": archives,
        }))
        .unwrap(),
    )
    .unwrap();

    let mut provider = PacsProvider::default();
    provider.bind(&profile);
    let index_source = "https://pacs.auto-lang.cn/v1/stable/index.json";
    let mapping = Mapping {
        provider: "auto-pacs".to_owned(),
        package_id: id.to_owned(),
        source: Some(index_source.to_owned()),
        scope: Scope::User,
        platform: Some(current_platform()),
        support: Support {
            install: true,
            update: false,
            uninstall: false,
        },
        version: Some(version.to_owned()),
    };
    let observed = provider.observe(&mapping).unwrap();
    assert!(observed.installed.is_none());
    let root = dir.path().join("install-root");
    let resolution = provider
        .resolve_at(Op::Install, &mapping, &observed, Some(&root))
        .unwrap();
    assert_eq!(resolution.target_version.as_deref(), Some(version));
    assert_eq!(resolution.estimated_download_bytes, Some(zip_bytes.len() as u64));
    assert_eq!(
        resolution.install_path.as_deref(),
        Some(root.join("apps").join(id).as_path())
    );
    provider.prepare_install(&resolution).unwrap();

    let task = Task {
        schema_version: SCHEMA_VERSION,
        interface: Interface,
        task_id: "job_offline_zip".to_owned(),
        idempotency_key: None,
        plan_id: "plan_offline_zip".to_owned(),
        op: Op::Install,
        id: id.to_owned(),
        title: "AutoScape".to_owned(),
        target: ProviderRef {
            provider: mapping.provider.clone(),
            package_id: mapping.package_id.clone(),
            source: mapping.source.clone(),
            scope: mapping.scope,
        },
        state: TaskState::Preparing,
        target_version: Some(version.to_owned()),
        created_at_ms: 0,
        updated_at_ms: 0,
        attempts: 1,
        state_token: None,
        before: None,
        after: None,
        outcome: None,
        progress: None,
        failure: None,
        recovered: false,
        events: Vec::new(),
    };
    let mut progress = Vec::new();
    let outcome = provider
        .execute_with_progress(&task, &resolution, &mut |event| progress.push(format!("{event:?}")))
        .unwrap();
    assert_eq!(outcome.exit_code, Some(0));
    assert!(outcome.stdout_tail.as_deref().unwrap().contains("Downloaded ZIP removed"));
    assert!(!progress.is_empty());

    let installed = root.join("apps").join(id);
    assert!(installed.join(format!("{id}.exe")).is_file());
    assert!(installed.join("resources/release-manifest.json").is_file());
    assert!(installed.join(".auto-install.json").is_file());
    assert!(!installed.join("download.zip").exists());
    let staging_left: Vec<_> = std::fs::read_dir(root.join("apps"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".auto-stage-")
        })
        .collect();
    assert!(staging_left.is_empty(), "staging directory must be cleaned");

    let after = provider.observe(&mapping).unwrap();
    let entry = after.installed.as_ref().unwrap();
    assert_eq!(entry.package.package_id, id);
    assert_eq!(entry.package.source.as_deref(), Some(index_source));
    assert_eq!(entry.version.as_deref(), Some(version));
    assert_eq!(entry.ownership, Ownership::Managed);
    assert_eq!(entry.install_path.as_deref(), Some(installed.as_path()));
    assert!(provider.desired_met(&task, &after));
    let inventory = provider.inventory().unwrap();
    assert_eq!(inventory.len(), 1);
    assert_eq!(inventory[0].package.package_id, id);
    assert_eq!(inventory[0].version.as_deref(), Some(version));
    assert_eq!(inventory[0].package.source.as_deref(), Some(index_source));

    assert!(t.elapsed() < Duration::from_secs(10));
}

// ---------------------------------------------------------------------------
// V-05: CLI and host share one profile, task store and inventory.
// ---------------------------------------------------------------------------

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn resolve_fake_host() -> PathBuf {
    if let Some(path) = std::env::var_os("AUTO_INSTALL_TEST_FAKE_HOST") {
        return PathBuf::from(path);
    }
    let name = if cfg!(windows) { "fake-host.exe" } else { "fake-host" };
    let candidates = [
        repo_root().join("target/debug").join(name),
        repo_root().join("target/debug/deps").join(name),
    ];
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "fake-host binary not found; build `cargo build --locked --offline -p auto-man-install --bin fake-host`"
            )
        })
}

fn resolve_auto_cli() -> PathBuf {
    if let Some(path) = std::env::var_os("AUTO_INSTALL_TEST_AUTO_BIN") {
        return PathBuf::from(path);
    }
    let name = if cfg!(windows) { "auto.exe" } else { "auto" };
    let candidates = [
        repo_root().join("core/target/debug").join(name),
        repo_root().join("target/debug").join(name),
    ];
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "Core auto binary not found; build `cargo build --locked --offline --manifest-path core/Cargo.toml -p auto --no-default-features --features core`"
            )
        })
}

fn nix_catalog(path: &Path, ids: &[(&str, &str)]) {
    let items: Vec<Value> = ids
        .iter()
        .map(|(id, title)| {
            json!({
                "id": id,
                "title": title,
                "summary": format!("{title} fixture"),
                "keywords": [id],
                "item_kind": "application",
                "mappings": [{
                    "provider": "nix",
                    "package_id": id,
                    "source": "nixpkgs",
                    "scope": "user",
                    "platform": {
                        "os": std::env::consts::OS,
                        "arch": std::env::consts::ARCH
                    },
                    "support": {"install": true, "update": false, "uninstall": false}
                }]
            })
        })
        .collect();
    let catalog = json!({
        "schema": CATALOG_SCHEMA,
        "revision": "nix-fixture-1",
        "items": items
    });
    std::fs::write(path, serde_json::to_string_pretty(&catalog).unwrap()).unwrap();
}

fn run_auto_cli(auto: &Path, envs: &[(&str, &str)], args: &[&str], cwd: &Path) -> Value {
    let mut cmd = Command::new(auto);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let output = cmd.output().expect("run Core auto CLI");
    assert!(
        output.status.success(),
        "auto {args:?} failed ({})\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "auto {args:?} did not print JSON: {e}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn poll_host_task(port: u16, task_id: &str, cred: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let req = get_request(
            &format!("/api/tasks/{task_id}?interface_version=auto.install%2F1"),
            Some(&format!("Bearer {cred}")),
        );
        let raw = blocking_http(port, &req).unwrap();
        let (status, body) = parse_response(&raw);
        if status == 200
            && body["state"]
                .as_str()
                .is_some_and(|state| matches!(state, "succeeded" | "failed" | "interrupted"))
        {
            return body;
        }
        assert!(Instant::now() < deadline, "task {task_id} did not settle: {body}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn v05_cli_and_host_share_task_store_and_inventory() {
    let t = Instant::now();
    let fake_host = resolve_fake_host();
    let auto = resolve_auto_cli();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let catalog = root.join("catalog.json");
    nix_catalog(&catalog, &[("alpha", "Alpha"), ("beta", "Beta")]);
    let profile = root.join("nix-profile");
    let policy = state.join("policy.json");
    std::fs::write(
        &policy,
        serde_json::to_vec(make_policy().as_ref()).unwrap(),
    )
    .unwrap();
    let envs_owned = vec![
        ("AUTO_INSTALL_STATE_DIR", state.to_str().unwrap().to_owned()),
        ("AUTO_INSTALL_CATALOG", catalog.to_str().unwrap().to_owned()),
        ("AUTO_INSTALL_PROVIDER", "nix".to_owned()),
        ("AUTO_INSTALL_NIX_BIN", fake_host.to_str().unwrap().to_owned()),
        ("AUTO_INSTALL_NIX_PROFILE", profile.to_str().unwrap().to_owned()),
        ("AUTO_INSTALL_POLICY", policy.to_str().unwrap().to_owned()),
        ("LOCALAPPDATA", root.join("localappdata").to_str().unwrap().to_owned()),
        ("XDG_STATE_HOME", root.join("xdg-state").to_str().unwrap().to_owned()),
    ];
    let envs: Vec<(&str, &str)> = envs_owned
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();

    let host = PathBuf::from(env!("CARGO_BIN_EXE_auto-install-ui-host"));
    let port = free_port();
    let mut host_proc = spawn_host_binary(
        &host,
        &state,
        &port.to_string(),
        &catalog,
        &policy,
        "nix",
        &root.join("host-v05.log"),
        &[
            ("AUTO_INSTALL_NIX_BIN", fake_host.to_str().unwrap()),
            ("AUTO_INSTALL_NIX_PROFILE", profile.to_str().unwrap()),
        ],
    );
    wait_host_ready(&mut host_proc);

    // 1. CLI installs alpha in the shared profile.
    let cli_task = run_auto_cli(&auto, &envs, &["install", "alpha", "--yes"], root);
    assert_eq!(cli_task["state"], "succeeded", "{cli_task}");
    let alpha_task_id = cli_task["task_id"].as_str().unwrap().to_owned();
    assert_eq!(cli_task["id"], "alpha");
    assert_eq!(cli_task["target"]["provider"], "nix");
    assert_eq!(cli_task["after"]["version"], "1.0.0");
    assert_eq!(cli_task["after"]["source"], "nixpkgs");

    // 2. Host plans and submits beta, then the client connection closes.
    let plan_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "id": "beta",
        "op": "install",
        "scope": "user"
    })
    .to_string();
    let (status, plan) = parse_response(
        &blocking_http(port, &post_request("/api/plan", &plan_body)).unwrap(),
    );
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["target"]["package_id"], "beta");
    let submit_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": plan["plan_id"],
        "idempotency_key": "host-beta-1"
    })
    .to_string();
    let (status, receipt) = parse_response(
        &blocking_http(port, &post_request("/api/submit", &submit_body)).unwrap(),
    );
    assert_eq!(status, 200, "{receipt}");
    let beta_task_id = receipt["task_id"].as_str().unwrap().to_owned();

    // 3. Reconnect after the client closed; both entries read the same task.
    let host_beta = poll_host_task(port, &beta_task_id, "rw-cred");
    assert_eq!(host_beta["state"], "succeeded", "{host_beta}");
    assert_eq!(host_beta["task_id"], beta_task_id);
    let cli_beta = run_auto_cli(&auto, &envs, &["install", "task", &beta_task_id], root);
    assert_eq!(cli_beta["state"], "succeeded", "{cli_beta}");
    assert_eq!(cli_beta["task_id"], host_beta["task_id"]);
    assert_eq!(cli_beta["target"], host_beta["target"]);
    assert_eq!(cli_beta["target_version"], host_beta["target_version"]);
    assert_eq!(cli_beta["after"], host_beta["after"]);

    // The CLI's first task is visible to the host too.
    let req = get_request(
        &format!("/api/tasks/{alpha_task_id}?interface_version=auto.install%2F1"),
        Some("Bearer rw-cred"),
    );
    let (status, host_alpha) = parse_response(&blocking_http(port, &req).unwrap());
    assert_eq!(status, 200, "{host_alpha}");
    assert_eq!(host_alpha["state"], "succeeded");
    assert_eq!(host_alpha["id"], "alpha");

    // 4. Inventory from HTTP and CLI agrees entry-for-entry.
    let (status, host_inv) = parse_response(&blocking_http(port, &auth_get(
        "/api/inventory?interface_version=auto.install%2F1",
        "rw-cred",
    ))
    .unwrap());
    assert_eq!(status, 200, "{host_inv}");
    let cli_inv = run_auto_cli(&auto, &envs, &["install", "inventory"], root);
    let host_by_id: BTreeMap<&str, &Value> = host_inv["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry["package_id"].as_str().unwrap(), entry))
        .collect();
    let cli_by_id: BTreeMap<&str, &Value> = cli_inv["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (entry["package_id"].as_str().unwrap(), entry))
        .collect();
    assert_eq!(host_by_id.keys().collect::<Vec<_>>(), cli_by_id.keys().collect::<Vec<_>>());
    assert!(host_by_id.contains_key("alpha"));
    assert!(host_by_id.contains_key("beta"));
    for id in ["alpha", "beta"] {
        assert_eq!(host_by_id[id], cli_by_id[id], "inventory entry {id}");
    }
    assert_eq!(host_inv["state_token"], cli_inv["state_token"]);

    // Both readbacks share the installed profile and task store on disk.
    let elements = std::fs::read_to_string(format!("{}.elements.json", profile.display())).unwrap();
    let elements: Value = serde_json::from_str(&elements).unwrap();
    let attrs: Vec<&str> = elements
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["attrPath"].as_str())
        .collect();
    assert!(attrs.iter().any(|a| a.ends_with("#alpha")), "{attrs:?}");
    assert!(attrs.iter().any(|a| a.ends_with("#beta")), "{attrs:?}");
    let store = std::fs::read_to_string(state.join("tasks.json")).unwrap();
    assert!(store.contains(&alpha_task_id));
    assert!(store.contains(&beta_task_id));

    host_proc.stop();
    assert!(t.elapsed() < Duration::from_secs(10));
}

// ---------------------------------------------------------------------------
// V-06: idempotency, stale revision, interleaved tasks and retry semantics.
// ---------------------------------------------------------------------------

async fn plan_and_submit(
    addr: SocketAddr,
    id: &str,
    key: Option<&str>,
    op: &str,
) -> (u16, Value) {
    let plan_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "id": id,
        "op": op,
        "scope": "user"
    })
    .to_string();
    let (status, plan) = parse_response(&http_raw(addr, &post_request("/api/plan", &plan_body)).await);
    if status != 200 {
        return (status, plan);
    }
    let submit_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": plan["plan_id"],
        "idempotency_key": key
    })
    .to_string();
    parse_response(&http_raw(addr, &post_request("/api/submit", &submit_body)).await)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v06_idempotency_revision_interleaving_and_retry() {
    let t = Instant::now();
    let h = setup();
    let (addr, server) = start_server(Arc::clone(&h.sess)).await;

    // Same plan and key yields one task; repeated receipt is `existing`.
    let plan_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "id": "alpha",
        "op": "install",
        "scope": "user"
    })
    .to_string();
    let (status, plan) = parse_response(&http_raw(addr, &post_request("/api/plan", &plan_body)).await);
    assert_eq!(status, 200, "{plan}");
    let submit_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": plan["plan_id"],
        "idempotency_key": "same-key"
    })
    .to_string();
    let (status, r1) = parse_response(&http_raw(addr, &post_request("/api/submit", &submit_body)).await);
    assert_eq!(status, 200, "{r1}");
    let (status, r2) = parse_response(&http_raw(addr, &post_request("/api/submit", &submit_body)).await);
    assert_eq!(status, 200, "{r2}");
    assert_eq!(r1["task_id"], r2["task_id"]);
    assert_eq!(r2["status"], "existing");
    let first_task = r1["task_id"].as_str().unwrap().to_owned();
    let done = wait_task_done(addr, &first_task, "rw-cred").await;
    assert_eq!(done["state"], "succeeded", "{done}");

    // Another plan with the same key and a different target is a conflict and
    // performs no second activation.
    let (status, conflict) = plan_and_submit(addr, "beta", Some("same-key"), "install").await;
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(conflict["code"], "idempotency_conflict");
    assert!(MockProvider::marker(&h.root, "beta").exists() == false);
    assert_eq!(h.svc.tasks().unwrap().tasks.len(), 1);

    // Changing the catalog revision invalidates an already-produced plan.
    let (status, stale_plan) = parse_response(&http_raw(addr, &post_request(
        "/api/plan",
        &json!({
            "interface_version": INTERFACE,
            "cred": "rw-cred",
            "id": "sample-note",
            "op": "install",
            "scope": "user"
        })
        .to_string(),
    ))
    .await);
    assert_eq!(status, 200, "{stale_plan}");
    write_catalog(&h.cat_path, "rev-2", "1.0.0");
    let stale_submit = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": stale_plan["plan_id"],
        "idempotency_key": "stale-key"
    })
    .to_string();
    let (status, stale) = parse_response(&http_raw(addr, &post_request("/api/submit", &stale_submit)).await);
    assert_eq!(status, 409, "{stale}");
    assert_eq!(stale["code"], "state_changed");
    assert!(!MockProvider::marker(&h.root, "sample-note").exists());
    assert_eq!(h.svc.tasks().unwrap().tasks.len(), 1);

    // Interleaving: hold the first task inside the provider while a second
    // submit is already queued behind the profile lock; both must finish.
    let execute_gate = Gate::new();
    h.behavior.lock().unwrap().block_first_execute = Some(Arc::clone(&execute_gate));
    let (status, first_receipt) = plan_and_submit(addr, "sample-note", Some("interleave-1"), "install").await;
    assert_eq!(status, 200, "{first_receipt}");
    let wait_deadline = Instant::now() + Duration::from_secs(2);
    while !execute_gate.entered.load(Ordering::SeqCst) {
        assert!(Instant::now() < wait_deadline, "first drive never reached the provider");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(h.sess.has_active_tasks(), "first drive must still be active");
    let second = tokio::spawn(async move {
        plan_and_submit(addr, "cpp-tool", Some("interleave-2"), "install").await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !second.is_finished(),
        "second submit must still be waiting behind the active first drive"
    );
    execute_gate.release();
    let (status, second_receipt) = second.await.unwrap();
    assert_eq!(status, 200, "{second_receipt}");
    let first_task = first_receipt["task_id"].as_str().unwrap().to_owned();
    let second_task = second_receipt["task_id"].as_str().unwrap().to_owned();
    let first_done = wait_task_done(addr, &first_task, "rw-cred").await;
    let second_done = wait_task_done(addr, &second_task, "rw-cred").await;
    assert_eq!(first_done["state"], "succeeded", "{first_done}");
    assert_eq!(second_done["state"], "succeeded", "{second_done}");
    assert!(MockProvider::marker(&h.root, "sample-note").exists());
    assert!(MockProvider::marker(&h.root, "cpp-tool").exists());

    // Retryable failure: retry only produces a fresh plan; confirming it
    // succeeds and leaves the previously installed application untouched.
    let (status, installed) = plan_and_submit(addr, "retry-app", Some("retry-install"), "install").await;
    assert_eq!(status, 200, "{installed}");
    let installed_task = installed["task_id"].as_str().unwrap().to_owned();
    assert_eq!(wait_task_done(addr, &installed_task, "rw-cred").await["state"], "succeeded");
    assert_eq!(std::fs::read_to_string(MockProvider::marker(&h.root, "retry-app")).unwrap(), "1.0.0");

    write_catalog(&h.cat_path, "rev-3", "2.0.0");
    let (status, update_plan) = parse_response(&http_raw(addr, &post_request(
        "/api/plan",
        &json!({
            "interface_version": INTERFACE,
            "cred": "rw-cred",
            "id": "retry-app",
            "op": "update",
            "scope": "user"
        })
        .to_string(),
    ))
    .await);
    assert_eq!(status, 200, "{update_plan}");
    h.behavior.lock().unwrap().execute_failures = 1;
    let update_submit = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": update_plan["plan_id"],
        "idempotency_key": "retry-update-fail"
    })
    .to_string();
    let (status, failed_receipt) = parse_response(&http_raw(addr, &post_request("/api/submit", &update_submit)).await);
    assert_eq!(status, 200, "{failed_receipt}");
    let failed_task = failed_receipt["task_id"].as_str().unwrap().to_owned();
    let failed = wait_task_done(addr, &failed_task, "rw-cred").await;
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["failure"]["retryable"], true);
    assert_eq!(
        std::fs::read_to_string(MockProvider::marker(&h.root, "retry-app")).unwrap(),
        "1.0.0",
        "failed update must keep the previous version"
    );

    let tasks_before_retry = h.svc.tasks().unwrap().tasks.len();
    let retry_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "task_id": failed_task
    })
    .to_string();
    let (status, retried_plan) = parse_response(&http_raw(addr, &post_request("/api/retry", &retry_body)).await);
    assert_eq!(status, 200, "{retried_plan}");
    assert_ne!(retried_plan["plan_id"], update_plan["plan_id"]);
    assert_eq!(retried_plan["op"], "update");
    assert_eq!(retried_plan["target_version"], "2.0.0");
    assert_eq!(h.svc.tasks().unwrap().tasks.len(), tasks_before_retry, "retry only previews");
    let retry_submit = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": retried_plan["plan_id"],
        "idempotency_key": "retry-update-ok"
    })
    .to_string();
    let (status, retry_receipt) = parse_response(&http_raw(addr, &post_request("/api/submit", &retry_submit)).await);
    assert_eq!(status, 200, "{retry_receipt}");
    let retry_task = retry_receipt["task_id"].as_str().unwrap().to_owned();
    assert_eq!(wait_task_done(addr, &retry_task, "rw-cred").await["state"], "succeeded");
    assert_eq!(std::fs::read_to_string(MockProvider::marker(&h.root, "retry-app")).unwrap(), "2.0.0");

    // Successful and non-retryable tasks refuse re-preview.
    let retry_succeeded = post_request(
        "/api/retry",
        &json!({
            "interface_version": INTERFACE,
            "cred": "rw-cred",
            "task_id": installed_task
        })
        .to_string(),
    );
    let (status, body) = parse_response(&http_raw(addr, &retry_succeeded).await);
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "unsupported_action");

    // Provider disappears between submit and drive -> non-retryable failure.
    let h2 = setup_with(make_policy(), Behavior::default(), "rev-1", "1.0.0");
    let (addr2, server2) = start_server(Arc::clone(&h2.sess)).await;
    let plan = h2
        .sess
        .plan_action(&CallerAuth::new("rw-cred"), "alpha", Op::Install, Some(Scope::User))
        .unwrap();
    let receipt = h2
        .svc
        .submit(&plan.plan_id, Some("nonretry-key"), false)
        .unwrap();
    h2.behavior.lock().unwrap().availability_failure = true;
    h2.sess
        .submit_action(&CallerAuth::new("rw-cred"), &plan.plan_id, Some("nonretry-key"))
        .unwrap();
    h2.sess.wait_for_background_worker();
    let failed = h2.svc.task(&receipt.task_id).unwrap();
    assert_eq!(failed.state, TaskState::Failed);
    assert_eq!(failed.failure.as_ref().unwrap().retryable, false);
    let non_retryable = post_request(
        "/api/retry",
        &json!({
            "interface_version": INTERFACE,
            "cred": "rw-cred",
            "task_id": receipt.task_id
        })
        .to_string(),
    );
    let (status, body) = parse_response(&http_raw(addr2, &non_retryable).await);
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "unsupported_action");
    server2.abort();

    server.abort();
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v06_state_token_change_and_plan_expiry_over_http() {
    let t = Instant::now();
    let h = setup();
    let (addr, server) = start_server(Arc::clone(&h.sess)).await;

    // A state-token change after preview invalidates submit even when the
    // catalog revision did not move.
    let plan_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "id": "sample-note",
        "op": "install",
        "scope": "user"
    })
    .to_string();
    let (status, plan) = parse_response(&http_raw(addr, &post_request("/api/plan", &plan_body)).await);
    assert_eq!(status, 200, "{plan}");
    h.installed
        .lock()
        .unwrap()
        .insert("sample-note".to_owned(), "9.9.9".to_owned());
    let submit_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": plan["plan_id"],
        "idempotency_key": "state-token-key"
    })
    .to_string();
    let (status, changed) = parse_response(&http_raw(addr, &post_request("/api/submit", &submit_body)).await);
    assert_eq!(status, 409, "{changed}");
    assert_eq!(changed["code"], "state_changed");
    assert!(h.svc.tasks().unwrap().tasks.is_empty());
    assert!(!MockProvider::marker(&h.root, "sample-note").exists());
    server.abort();

    // Plan expiry keeps the existing status mapping (500) and creates no task.
    let h_exp = setup_with_ttl(
        make_policy(),
        Behavior::default(),
        "rev-exp",
        "1.0.0",
        1,
    );
    let (exp_addr, exp_server) = start_server(Arc::clone(&h_exp.sess)).await;
    let exp_plan_body = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "id": "alpha",
        "op": "install",
        "scope": "user"
    })
    .to_string();
    let (status, exp_plan) =
        parse_response(&http_raw(exp_addr, &post_request("/api/plan", &exp_plan_body)).await);
    assert_eq!(status, 200, "{exp_plan}");
    tokio::time::sleep(Duration::from_millis(5)).await;
    let exp_submit = json!({
        "interface_version": INTERFACE,
        "cred": "rw-cred",
        "plan_id": exp_plan["plan_id"],
        "idempotency_key": "expired-key"
    })
    .to_string();
    let (status, expired) =
        parse_response(&http_raw(exp_addr, &post_request("/api/submit", &exp_submit)).await);
    assert_eq!(status, 500, "{expired}");
    assert_eq!(expired["code"], "plan_expired");
    assert!(h_exp.svc.tasks().unwrap().tasks.is_empty());
    assert!(!MockProvider::marker(&h_exp.root, "alpha").exists());
    exp_server.abort();
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[test]
fn ui_search_cache_does_not_reject_a_newer_preview() {
    let t = Instant::now();
    let h = setup();
    let auth = CallerAuth::new("rw-cred");
    // A search records revision rev-1 in the UI cache.
    h.sess.search(&auth, "alpha").unwrap();
    assert_eq!(h.sess.state().catalog_revision.as_deref(), Some("rev-1"));
    // The catalog moves to rev-2 and a fresh preview is produced without
    // another search; submitting that current preview must be accepted.
    write_catalog(&h.cat_path, "rev-2", "1.0.0");
    let plan = h
        .sess
        .plan_action(&auth, "sample-note", Op::Install, Some(Scope::User))
        .unwrap();
    assert_eq!(plan.catalog_revision, "rev-2");
    let receipt = h
        .sess
        .submit_action(&auth, &plan.plan_id, Some("cache-key"))
        .unwrap();
    h.sess.wait_for_background_worker();
    assert_eq!(h.svc.task(&receipt.task_id).unwrap().state, TaskState::Succeeded);
    assert!(MockProvider::marker(&h.root, "sample-note").exists());
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_read_timeout_is_bounded() {
    let h = setup();
    let (addr, server) = start_server(Arc::clone(&h.sess)).await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /api/health HTTP/1.1\r\n")
        .await
        .unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let raw = String::from_utf8_lossy(&buf);
    assert!(raw.contains("400 Bad Request"), "{raw}");
    assert!(raw.contains("HTTP request was not completed within 5000 ms"), "{raw}");
    server.abort();
}
