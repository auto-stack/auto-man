//! PLAN-005 (`auto run -r av`): explicit checked-AV desktop entry over the public CLI.
//!
//! Preparation is an explicit pre-test build stage (never inside a test body):
//! `cargo build -p auto-ui-tools --bin auto-ui-tool --features ace-vue` in an
//! auto-ui checkout (add `linux-x11` on Linux: the window cases need the X11
//! backend), then `AUTO_UI_TOOL_BIN=<that exe>` (or the group-sibling default
//! below). A missing tool is a named preparation failure.
//!
//! Cases:
//! - no window: help discoverability, run flags beyond AV support refused before
//!   any tool spawn, missing tool, pre-AV tool (`AUTO005_PRE_AV_TOOL_BIN`).
//! - real window (the same public command): V-01 single-file trajectory via the
//!   tool's own evidence/trace, V-02 backend demo (package lane, merged), V-03
//!   legacy VM control + inherited-engine override, checked split topology.
//! - V-04 bad package refused, then the same entry recovers.
//!
//! AV routing is never judged by banner/title alone: every window case reads the
//! tool session's `AUTO_UI_ACE_ENTRY_TRACE` record (lane/topology/stage/exe).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Host/engine switches a case must set explicitly rather than inherit.
const CLEAR_ENV: &[&str] = &[
    "AUTO_ACE_CANDIDATE",
    "AUTO_HTTP_PORT",
    "AUTO_HTTP_BASE",
    "AUTO_UI_ENGINE",
    "AUTO_UI_BACK_TOPOLOGY",
    "AUTO_UI_AV_WINDOW",
    "AUTO_RQHOST_WELLKNOWN",
    "AUTO_UI_A2RMOD_DIR",
    "AUTO_UI_EVIDENCE_PATH",
    "AUTO_UI_SCRIPT",
    "AUTO_UI_HOLD_MS",
    "AUTO_UI_MIN_FRAMES",
    "AUTO_UI_INSTANCES",
    "AUTO_UI_ACE_ENTRY_TRACE",
    "AUTO_VM_MERGE",
    "AUTO_VM_WITH_HTTP",
    "AUTO_BACKEND_IMPL",
];

fn tool_file_name() -> String {
    if cfg!(windows) {
        "auto-ui-tool.exe".to_string()
    } else {
        "auto-ui-tool".to_string()
    }
}

/// The prepared same-version tool (explicit path, then the plan group's
/// sibling auto-ui checkout). Missing = named preparation failure.
fn prepared_tool() -> PathBuf {
    if let Some(p) = std::env::var_os("AUTO_UI_TOOL_BIN") {
        let p = PathBuf::from(p);
        assert!(
            p.is_file(),
            "AUTO_UI_TOOL_BIN does not exist: {}",
            p.display()
        );
        return p;
    }
    let sibling = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../auto-ui/target/debug")
        .join(tool_file_name());
    if sibling.is_file() {
        return sibling;
    }
    panic!(
        "preparation failure: auto-ui-tool is not prepared — run `cargo build -p auto-ui-tools --bin auto-ui-tool --features ace-vue` in the auto-ui checkout and set AUTO_UI_TOOL_BIN"
    )
}

/// A pre-PLAN-005 tool for the named-refusal control (opt-in: it is a frozen
/// external binary, not something a test may build).
fn pre_av_tool() -> Option<PathBuf> {
    let p = std::env::var_os("AUTO005_PRE_AV_TOOL_BIN").map(PathBuf::from)?;
    assert!(
        p.is_file(),
        "AUTO005_PRE_AV_TOOL_BIN does not exist: {}",
        p.display()
    );
    Some(p)
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "p005-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir scratch");
    dir
}

fn copy_tree(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("mkdir dst");
    for entry in std::fs::read_dir(src).expect("readdir").flatten() {
        let from = entry.path();
        if matches!(
            from.file_name().and_then(|n| n.to_str()),
            Some("gen" | "target" | "node_modules" | "rust-workspace")
        ) {
            continue;
        }
        let to = dst.join(from.file_name().unwrap());
        if from.is_dir() {
            copy_tree(&from, &to);
        } else {
            std::fs::copy(&from, &to).expect("copy file");
        }
    }
}

/// Stage the unmodified `002-counter` example with its original theme
/// dependency (`../../../packages/themes`), as the owner repo lays it out.
fn stage_counter(tag: &str) -> PathBuf {
    let ui_root = locate_auto_ui_root();
    let root = scratch(tag);
    copy_tree(
        &ui_root.join("packages/themes"),
        &root.join("packages/themes"),
    );
    copy_tree(
        &ui_root.join("examples/ui/002-counter"),
        &root.join("examples/ui/002-counter"),
    );
    root
}

fn locate_auto_ui_root() -> PathBuf {
    if let Some(root) = std::env::var_os("AUTO_UI_ROOT") {
        let p = PathBuf::from(root);
        if p.join("examples/ui/002-counter").is_dir() {
            return p;
        }
    }
    let sibling = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../auto-ui");
    assert!(
        sibling.join("examples/ui/002-counter").is_dir(),
        "cannot locate auto-ui checkout (set AUTO_UI_ROOT): {}",
        sibling.display()
    );
    sibling
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plan005/av_backend_demo")
}

/// Stage a writable copy of the backend demo fixture.
fn stage_backend_demo(tag: &str, ping_result: &str) -> PathBuf {
    let root = scratch(tag);
    let demo = root.join("av_backend_demo");
    copy_tree(&fixture(), &demo);
    let api = demo.join("src/back/api.at");
    // PLAN-1324: the product manifest can declare a development port even
    // when the checked desktop has its own session. Port zero cannot serve
    // the result, so a mistaken rewrite to loopback must fail this test.
    let pac = demo.join("pac.at");
    let mut manifest = std::fs::read_to_string(&pac).unwrap();
    manifest.push_str("\nback_port: 0\n");
    std::fs::write(pac, manifest).unwrap();
    let text = std::fs::read_to_string(&api).unwrap();
    assert!(text.contains(r#"#[api(method = "GET", path = "/api/ping")]"#));
    assert!(std::fs::read_to_string(demo.join("src/front/app.at"))
        .unwrap()
        .contains(r#"Http.get_json("/api/ping")"#));
    std::fs::write(
        &api,
        text.replace("return 42", &format!("return {ping_result}")),
    )
    .unwrap();
    root
}

struct Outcome {
    success: bool,
    log: String,
    elapsed: Duration,
}

/// Run the public CLI with a clean engine environment plus explicit overrides.
/// `quit_after`: substring which, once seen in the child's combined output,
/// sends the interactive `q` line on stdin (the legacy VM window's real close
/// channel — it has no tick script).
fn run_cli(dir: &Path, args: &[&str], envs: &[(&str, &str)], quit_after: Option<&str>) -> Outcome {
    let started = Instant::now();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_auto"));
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in CLEAR_ENV {
        cmd.env_remove(key);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn auto");
    let log = Arc::new(Mutex::new(String::new()));
    let reader = |stream: Box<dyn std::io::Read + Send>| {
        let log = Arc::clone(&log);
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let mut log = log.lock().unwrap();
                log.push_str(&line);
                log.push('\n');
            }
        })
    };
    let readers = [
        reader(Box::new(child.stdout.take().unwrap())),
        reader(Box::new(child.stderr.take().unwrap())),
    ];
    // The child owns its stdin after the quit line; the overall deadline
    // bounds a window that never reaches its close channel.
    let deadline = Instant::now() + Duration::from_secs(20);
    if let Some(marker) = quit_after {
        while Instant::now() < deadline {
            if log.lock().unwrap().contains(marker) {
                let _ = child.stdin.as_mut().expect("stdin").write_all(b"q\n");
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    let success = loop {
        match child.try_wait().expect("wait auto") {
            Some(status) => break status.success(),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            None => std::thread::sleep(Duration::from_millis(40)),
        }
    };
    for reader in readers {
        let _ = reader.join();
    }
    let text = log.lock().unwrap().clone();
    Outcome {
        success,
        log: text,
        elapsed: started.elapsed(),
    }
}

fn read_trace(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// A host pid is gone once `tasklist` no longer lists it (session reclamation).
/// On Linux the same question is answered from `/proc`: no entry, or a zombie
/// awaiting its parent's reap, is not a live session owner.
fn process_alive(pid: u32) -> bool {
    if !cfg!(windows) {
        if std::path::Path::new("/proc").is_dir() {
            return std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|stat| {
                    !stat
                        .rsplit_once(')')
                        .is_some_and(|(_, rest)| rest.starts_with(" Z"))
                })
                .unwrap_or(false);
        }
        return Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
    }
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .expect("tasklist");
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().any(|line| line.contains(&format!(" {pid} ")))
}

fn report(case: &str, elapsed: Duration) {
    eprintln!("[plan005] {case} elapsed={:.3}s", elapsed.as_secs_f64());
    assert!(
        elapsed <= Duration::from_secs(10),
        "{case} exceeded the 10s new-case gate: {:.3}s",
        elapsed.as_secs_f64()
    );
}

#[test]
fn p005_run_help_lists_av_render() {
    let started = Instant::now();
    let out = run_cli(&scratch("help"), &["run", "--help"], &[], None);
    report("p005_run_help_lists_av_render", started.elapsed());
    assert!(out.success, "{}", out.log);
    assert!(
        out.log.contains("`av` = checked AV desktop"),
        "`-r/--render av` must be discoverable in `auto run --help`:\n{}",
        out.log
    );
}

#[test]
fn p1324_rs_selects_checked_split_desktop_under_the_candidate_gate() {
    let started = Instant::now();
    let root = scratch("rs-split-candidate");
    let missing = root.join("no-such-tool.exe");
    let demo = fixture();
    let result = run_cli(
        &root,
        &[
            "run",
            "-d",
            demo.to_str().unwrap(),
            "-r",
            " RS ",
            "--no-merge",
        ],
        &[
            ("AUTO_ACE_CANDIDATE", "1"),
            ("AUTO_UI_ENGINE", "ace"),
            ("AUTO_UI_TOOL_BIN", missing.to_str().unwrap()),
        ],
        None,
    );
    assert!(
        !result.success,
        "The tool was deliberately absent: {}",
        result.log
    );
    assert!(
        result
            .log
            .contains("A2R desktop: engine=a2r, topology=split (--no-merge)")
            && result.log.contains("auto-ui-tool discovery failed"),
        "Expected checked A2R admission and explicit topology before tool discovery:
{}",
        result.log
    );
    report(
        "p1324_rs_selects_checked_split_desktop_under_the_candidate_gate",
        started.elapsed(),
    );
}

/// Flags beyond what the checked AV supports are refused by name before any
/// tool is discovered or spawned (the tool path points nowhere on purpose).
#[test]
fn p005_av_refuses_flags_beyond_av_support_before_any_tool() {
    let started = Instant::now();
    let root = scratch("flags");
    let missing = root.join("no-such-tool.exe");
    let missing = missing.to_str().unwrap();
    let demo = fixture();
    for (args, needle) in [
        (
            vec!["run", "-d", demo.to_str().unwrap(), "-r", "av", "-q"],
            "-q/--render-queue",
        ),
        (
            vec![
                "run",
                "-d",
                demo.to_str().unwrap(),
                "-r",
                "av",
                "--server",
                "vm",
            ],
            "--server=vm",
        ),
        (
            vec![
                "run",
                "-d",
                demo.to_str().unwrap(),
                "-r",
                "av",
                "--server",
                "rust",
            ],
            "Rust 后端",
        ),
    ] {
        let out = run_cli(&root, &args, &[("AUTO_UI_TOOL_BIN", missing)], None);
        assert!(!out.success, "{args:?} must fail:\n{}", out.log);
        assert!(
            out.log.contains(needle),
            "{args:?} must name the refused flag `{needle}`:\n{}",
            out.log
        );
        assert!(
            !out.log.contains("discovery failed"),
            "{args:?} must be refused before tool discovery:\n{}",
            out.log
        );
    }
    report(
        "p005_av_refuses_flags_beyond_av_support_before_any_tool",
        started.elapsed(),
    );
}

#[test]
fn p005_av_allows_pac_rust_api_with_auto_back_and_refuses_rust_only_back() {
    let root = scratch("rust-api-gate");
    let missing = root.join("no-such-tool.exe");
    let missing = missing.to_str().unwrap();

    // Case A: pac.at has api: "rust" AND src/back/api.at exists -> reaches tool discovery
    let auto_back = root.join("with-auto-back");
    std::fs::create_dir_all(auto_back.join("src/front")).unwrap();
    std::fs::create_dir_all(auto_back.join("src/back")).unwrap();
    std::fs::write(
        auto_back.join("pac.at"),
        "name: \"demo\"\nversion: \"0.1.0\"\nscene: \"ui\"\nrender: \"vue\"\napi: \"rust\"\n",
    )
    .unwrap();
    std::fs::write(
        auto_back.join("src/front/app.at"),
        "widget App { view { text \"ok\" } }\n",
    )
    .unwrap();
    std::fs::write(
        auto_back.join("src/back/api.at"),
        "pub fn ping() str { return \"ok\" }\n",
    )
    .unwrap();
    let out = run_cli(
        &root,
        &["run", "-d", auto_back.to_str().unwrap(), "-r", "av"],
        &[("AUTO_UI_TOOL_BIN", missing)],
        None,
    );
    assert!(
        !out.log.contains("不支持 Rust 后端"),
        "pac.at api:rust with src/back/api.at must not be refused:\n{}",
        out.log
    );

    // Case B: pac.at has api: "rust" AND src/back/Cargo.toml without api.at -> refused
    let rust_only = root.join("rust-only-back");
    std::fs::create_dir_all(rust_only.join("src/front")).unwrap();
    std::fs::create_dir_all(rust_only.join("src/back")).unwrap();
    std::fs::write(
        rust_only.join("pac.at"),
        "name: \"demo\"\nversion: \"0.1.0\"\nscene: \"ui\"\nrender: \"vue\"\napi: \"rust\"\n",
    )
    .unwrap();
    std::fs::write(
        rust_only.join("src/front/app.at"),
        "widget App { view { text \"ok\" } }\n",
    )
    .unwrap();
    std::fs::write(
        rust_only.join("src/back/Cargo.toml"),
        "[package]\nname=\"back\"\n",
    )
    .unwrap();
    let out = run_cli(
        &root,
        &["run", "-d", rust_only.to_str().unwrap(), "-r", "av"],
        &[("AUTO_UI_TOOL_BIN", missing)],
        None,
    );
    assert!(!out.success);
    assert!(
        out.log.contains("Rust 后端"),
        "rust-only backend must be refused:\n{}",
        out.log
    );
}

#[test]
fn p005_av_missing_tool_is_named_refusal() {
    let started = Instant::now();
    let root = scratch("missing");
    let missing = root.join("no-such-tool.exe");
    let demo = fixture();
    let out = run_cli(
        &demo,
        &["run", "-r", "av"],
        &[("AUTO_UI_TOOL_BIN", missing.to_str().unwrap())],
        None,
    );
    report("p005_av_missing_tool_is_named_refusal", started.elapsed());
    assert!(!out.success, "missing tool must fail:\n{}", out.log);
    assert!(
        out.log.contains("auto-ui-tool discovery failed") && out.log.contains("AUTO_UI_TOOL_BIN"),
        "missing tool must be a named discovery failure:\n{}",
        out.log
    );
    assert!(
        !out.log.contains("checked AV desktop"),
        "no AV session may be reported without a tool:\n{}",
        out.log
    );
}

/// V-04 control: a tool that predates the `av` request identifier refuses by
/// name — the legacy VM result is never reported as an AV success.
#[test]
fn p005_v04_pre_av_tool_is_named_refusal() {
    let Some(old) = pre_av_tool() else {
        eprintln!("[plan005] p005_v04_pre_av_tool_is_named_refusal SKIPPED: AUTO005_PRE_AV_TOOL_BIN unset");
        return;
    };
    let started = Instant::now();
    let root = stage_counter("old-tool");
    let trace = root.join("trace.jsonl");
    let proj = root.join("examples/ui/002-counter");
    let out = run_cli(
        &proj,
        &["run", "-r", "av"],
        &[
            ("AUTO_UI_TOOL_BIN", old.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
        ],
        None,
    );
    report("p005_v04_pre_av_tool_is_named_refusal", started.elapsed());
    assert!(!out.success, "pre-AV tool must fail:\n{}", out.log);
    // The CLI wraps long diagnostics; match on unwrapped fragments.
    assert!(
        out.log.contains("does not serve the `av`")
            && out.log.contains("predates PLAN-005 AV support"),
        "the pre-AV tool must be a named refusal:\n{}",
        out.log
    );
    assert!(
        !out.log.contains("checked AV desktop") && !trace.exists(),
        "no AV session may start on a pre-AV tool:\n{}",
        out.log
    );
}

/// V-01: single front file, `auto run -r av` from the project directory.
/// Independent state trajectory 0→1→2→1→0 comes from the AV session's own
/// text-apply history; the trace proves the actual lane and the tool identity.
#[test]
fn p005_v01_counter_single_file_checked_av_trajectory() {
    let started = Instant::now();
    let tool = prepared_tool();
    let root = stage_counter("v01");
    let trace = root.join("trace.jsonl");
    let evidence = root.join("evidence.json");
    let proj = root.join("examples/ui/002-counter");
    let out = run_cli(
        &proj,
        &["run", "-r", "av"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
            ("AUTO_UI_EVIDENCE_PATH", evidence.to_str().unwrap()),
            // "+" , "+" , "-" , "Reset" , close — button targets in declaration order.
            (
                "AUTO_UI_SCRIPT",
                "3:click:0:2,5:click:0:2,7:click:0:0,9:click:0:1,11:close",
            ),
            ("AUTO_UI_HOLD_MS", "8000"),
            ("AUTO_UI_MIN_FRAMES", "4"),
        ],
        None,
    );
    report(
        "p005_v01_counter_single_file_checked_av_trajectory",
        started.elapsed(),
    );
    assert!(out.success, "`auto run -r av` failed:\n{}", out.log);
    assert!(
        out.log
            .contains("AV desktop: engine=ace, topology=merged (default)")
            && out.log.contains("Running checked AV desktop")
            && out.log.contains("[tool] run av -> Completed"),
        "the CLI must select and complete the checked AV session:\n{}",
        out.log
    );
    let trace = read_trace(&trace);
    let last = trace.last().expect("ace entry trace");
    assert_eq!(last["lane"], "single_file", "{last}");
    assert_eq!(last["stage"], "completed", "{last}");
    let traced_exe = last["exe"].as_str().expect("trace exe");
    assert_eq!(
        Path::new(traced_exe)
            .file_name()
            .map(|n| n.to_string_lossy().to_string()),
        Some(tool_file_name()),
        "the trace must come from the discovered tool itself: {last}"
    );
    assert!(
        std::fs::canonicalize(traced_exe).ok() == std::fs::canonicalize(&tool).ok(),
        "the traced session must be the prepared tool `{}`: {last}",
        tool.display()
    );
    let ev: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&evidence).expect("evidence json")).unwrap();
    assert_eq!(ev["engine"], "av", "{ev}");
    let history: Vec<Vec<String>> = ev["sessions"][0]["text_history"]
        .as_array()
        .expect("text_history")
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap().to_string())
                .collect()
        })
        .collect();
    let expected: [[&str; 1]; 5] = [
        ["Counter: 0"],
        ["Counter: 1"],
        ["Counter: 2"],
        ["Counter: 1"],
        ["Counter: 0"],
    ];
    assert!(
        history.len() == expected.len()
            && history
                .iter()
                .enumerate()
                .all(|(i, row)| row.as_slice() == expected[i]),
        "display trajectory must be 0→1→2→1→0, got {history:?}"
    );
    assert_eq!(
        ev["errors"].as_array().map(Vec::len),
        Some(0),
        "no session errors: {ev}"
    );
    assert_eq!(
        ev["sessions"][0]["closed"].as_bool(),
        Some(true),
        "closing the window must close the AV session: {ev}"
    );
    let pid = last["pid"].as_u64().expect("trace pid") as u32;
    assert!(
        !process_alive(pid),
        "the AV session process {pid} must be reclaimed after the window closes"
    );
}

/// V-02: a project with `src/back/api.at` reaches the AV package loader with
/// the merged topology; the button reads the real backend value.
#[test]
fn p005_v02_backend_demo_merged_reads_real_backend() {
    let started = Instant::now();
    let tool = prepared_tool();
    let root = stage_backend_demo("v02", "42");
    let trace = root.join("trace.jsonl");
    let evidence = root.join("evidence.json");
    let demo = root.join("av_backend_demo");
    let out = run_cli(
        &root,
        &["run", "-d", demo.to_str().unwrap(), "--render", "av"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
            ("AUTO_UI_EVIDENCE_PATH", evidence.to_str().unwrap()),
            ("AUTO_UI_SCRIPT", "3:click:0:0"),
            ("AUTO_UI_HOLD_MS", "8000"),
            ("AUTO_UI_MIN_FRAMES", "4"),
        ],
        None,
    );
    assert!(
        out.success,
        "`auto run -d <demo> --render av` failed:\n{}",
        out.log
    );
    assert!(
        out.log
            .contains("[ace-desktop] topology: merged (in-process backend, zero TCP)")
            && !out.log.contains("Backend API server port:"),
        "the package lane must run the backend in-process:\n{}",
        out.log
    );
    assert!(
        !out.log.contains("AutoVM HTTP server") && !out.log.contains("service launched"),
        "no independent backend listener or process may start:\n{}",
        out.log
    );
    let last = read_trace(&trace).pop().expect("ace entry trace");
    assert_eq!(last["lane"], "package", "{last}");
    assert_eq!(last["topology"], "merged", "{last}");
    assert_eq!(last["stage"], "completed", "{last}");
    let ev: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&evidence).expect("evidence json")).unwrap();
    let shown: Vec<String> = ev["frames"][0]["texts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        shown,
        ["Value: 42"],
        "the window must show the backend value: {ev}"
    );
    // The checked AV host no longer emits a legacy proxy REQ log. Check
    // the GET through the actual button handler and the two independent
    // backend values, including the state that drove the frame.
    assert_eq!(ev["dispatch_log"][0]["msg"], "Ask", "{ev}");
    assert_eq!(ev["dispatch_log"][0]["states"][0][1], "42", "{ev}");

    // Independent copy: only the backend return value changes → the window reads it back.
    let root73 = stage_backend_demo("v02-73", "73");
    let trace73 = root73.join("trace.jsonl");
    let evidence73 = root73.join("evidence.json");
    let demo73 = root73.join("av_backend_demo");
    let out73 = run_cli(
        &root73,
        &["run", "-d", demo73.to_str().unwrap(), "--render", "av"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace73.to_str().unwrap()),
            ("AUTO_UI_EVIDENCE_PATH", evidence73.to_str().unwrap()),
            ("AUTO_UI_SCRIPT", "3:click:0:0"),
            ("AUTO_UI_HOLD_MS", "8000"),
            ("AUTO_UI_MIN_FRAMES", "4"),
        ],
        None,
    );
    assert!(out73.success, "the 73 copy must run:\n{}", out73.log);
    let ev73: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&evidence73).expect("evidence json"))
            .unwrap();
    assert_eq!(ev73["dispatch_log"][0]["states"][0][1], "73", "{ev73}");
    assert_eq!(ev73["frames"][0]["texts"][0], "Value: 73", "{ev73}");
    // Closing the window reclaims both package sessions.
    for record in [
        last,
        read_trace(&trace73)
            .pop()
            .expect("ace entry trace (73 copy)"),
    ] {
        assert_eq!(record["stage"], "completed", "{record}");
        let pid = record["pid"].as_u64().expect("trace pid") as u32;
        assert!(
            !process_alive(pid),
            "the package session process {pid} must be reclaimed after the window closes"
        );
    }
    report(
        "p005_v02_backend_demo_merged_reads_real_backend",
        started.elapsed(),
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&root73);
}

/// V-03 control: on Windows `-r vm` is retired (`ace.ui/vm-retired`, PLAN-1275);
/// on non-Windows it still runs the legacy dynamic UI path.
#[test]
fn p005_v03_vm_control_is_legacy_vm_not_av() {
    let started = Instant::now();
    let tool = prepared_tool();
    let root = stage_counter("v03-vm");
    let trace = root.join("trace.jsonl");
    let proj = root.join("examples/ui/002-counter");
    if cfg!(windows) {
        let out = run_cli(
            &proj,
            &["run", "-r", "vm"],
            &[
                ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
                ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
            ],
            None,
        );
        report("p005_v03_vm_control_is_legacy_vm_not_av", started.elapsed());
        assert!(
            !out.success,
            "`auto run -r vm` must be refused on Windows:\n{}",
            out.log
        );
        assert!(
            out.log.contains("ace.ui/vm-retired"),
            "expected ace.ui/vm-retired refusal:\n{}",
            out.log
        );
        assert!(
            !trace.exists(),
            "no ACE entry trace may be written when `-r vm` is refused"
        );
        return;
    }
    let out = run_cli(
        &proj,
        &["run", "-r", "vm"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
        ],
        // The legacy window has no tick script: its real close channel is the
        // interactive `q` line, delivered once the session child is up.
        Some("AutoUI MCP: listening"),
    );
    report("p005_v03_vm_control_is_legacy_vm_not_av", started.elapsed());
    assert!(
        out.success,
        "`auto run -r vm` must still run and close on `q`:\n{}",
        out.log
    );
    assert!(
        out.log.contains("host exit requested") && out.log.contains("[tool] run vm -> Completed"),
        "the `q` line must close the legacy session cleanly:\n{}",
        out.log
    );
    assert!(
        out.log
            .contains("vm+vm merged mode: backend runs in-process")
            && out
                .log
                .contains("Running VM interpreter UI (backend: vm, merged)"),
        "the VM control must take the legacy dynamic UI path:\n{}",
        out.log
    );
    assert!(
        !out.log.contains("checked AV desktop") && !out.log.contains("[tool] AV session:"),
        "the VM control must not select an AV session:\n{}",
        out.log
    );
    assert!(
        !trace.exists(),
        "no ACE entry trace may be written by the legacy VM path"
    );
}

/// V-03 control: an explicit other engine inherited by the caller is overridden
/// only for the AV tool child — `-r av` still reaches the checked AV lane.
#[test]
fn p005_v03_av_overrides_inherited_engine_for_its_child() {
    let started = Instant::now();
    let tool = prepared_tool();
    let root = stage_counter("v03-inherit");
    let trace = root.join("trace.jsonl");
    let evidence = root.join("evidence.json");
    let proj = root.join("examples/ui/002-counter");
    let out = run_cli(
        &proj,
        &["run", "-r", "av"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ENGINE", "a2r"),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
            ("AUTO_UI_EVIDENCE_PATH", evidence.to_str().unwrap()),
            ("AUTO_UI_SCRIPT", "3:close"),
            ("AUTO_UI_HOLD_MS", "8000"),
            ("AUTO_UI_MIN_FRAMES", "2"),
        ],
        None,
    );
    report(
        "p005_v03_av_overrides_inherited_engine_for_its_child",
        started.elapsed(),
    );
    assert!(
        out.success,
        "`auto run -r av` failed under an inherited engine:\n{}",
        out.log
    );
    let last = read_trace(&trace).pop().expect("ace entry trace");
    assert_eq!(
        (last["lane"].as_str(), last["stage"].as_str()),
        (Some("single_file"), Some("completed")),
        "the AV child must run the checked AV lane regardless of the inherited engine: {last}"
    );
    let ev: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&evidence).expect("evidence json")).unwrap();
    assert_eq!(ev["engine"], "av", "{ev}");
}

/// `--no-merge` selects the checked split topology (a checked back proxy on
/// loopback), still the same public AV entry.
#[test]
fn p005_av_no_merge_selects_checked_split_topology() {
    let started = Instant::now();
    let tool = prepared_tool();
    let root = stage_backend_demo("split", "42");
    let trace = root.join("trace.jsonl");
    let evidence = root.join("evidence.json");
    let demo = root.join("av_backend_demo");
    let out = run_cli(
        &demo,
        &["run", "-r", "av", "--no-merge"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
            ("AUTO_UI_EVIDENCE_PATH", evidence.to_str().unwrap()),
            ("AUTO_UI_SCRIPT", "3:click:0:0"),
            ("AUTO_UI_HOLD_MS", "8000"),
            ("AUTO_UI_MIN_FRAMES", "4"),
        ],
        None,
    );
    report(
        "p005_av_no_merge_selects_checked_split_topology",
        started.elapsed(),
    );
    assert!(
        out.success,
        "`auto run -r av --no-merge` failed:\n{}",
        out.log
    );
    assert!(
        out.log
            .contains("AV desktop: engine=ace, topology=split (--no-merge)"),
        "the CLI must report the selected topology:\n{}",
        out.log
    );
    let last = read_trace(&trace).pop().expect("ace entry trace");
    assert_eq!(
        (last["lane"].as_str(), last["topology"].as_str()),
        (Some("package"), Some("split")),
        "{last}"
    );
    let ev: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&evidence).expect("evidence json")).unwrap();
    assert_eq!(ev["frames"][0]["texts"][0], "Value: 42", "{ev}");
}

/// V-04: a broken package entry is refused through the same public entry with
/// a distinguishable stage error, and a corrected input recovers on it.
#[test]
fn p005_v04_bad_package_refused_then_same_entry_recovers() {
    let started = Instant::now();
    let tool = prepared_tool();
    let root = stage_backend_demo("v04", "42");
    let trace = root.join("trace.jsonl");
    let evidence = root.join("evidence.json");
    let demo = root.join("av_backend_demo");
    let pac = demo.join("pac.at");
    let good = std::fs::read_to_string(&pac).unwrap();

    // Broken package: a `photo_root` that escapes the project root is refused
    // by the checked AV package plan (named stage `plan_failed`).
    std::fs::write(&pac, format!("{good}photo_root: \"../outside\"\n")).unwrap();
    let bad = run_cli(
        &demo,
        &["run", "-r", "av"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
        ],
        None,
    );
    assert!(!bad.success, "a broken package must fail:\n{}", bad.log);
    let last = read_trace(&trace)
        .pop()
        .expect("the broken package is traced at its refusal stage");
    assert_eq!(last["stage"], "plan_failed", "{last}");
    assert!(
        bad.log.contains("ace node desktop package:"),
        "the refusal must name the checked AV package stage:\n{}\n{last}",
        bad.log
    );
    assert!(
        !read_trace(&trace)
            .iter()
            .any(|r| r["stage"] == "loader_entered"),
        "no loader/window may be entered for a broken package:\n{}",
        bad.log
    );

    // Corrected input → the same entry recovers.
    std::fs::write(&pac, &good).unwrap();
    let out = run_cli(
        &demo,
        &["run", "-r", "av"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
            ("AUTO_UI_EVIDENCE_PATH", evidence.to_str().unwrap()),
            ("AUTO_UI_SCRIPT", "3:click:0:0"),
            ("AUTO_UI_HOLD_MS", "8000"),
            ("AUTO_UI_MIN_FRAMES", "4"),
        ],
        None,
    );
    report(
        "p005_v04_bad_package_refused_then_same_entry_recovers",
        started.elapsed(),
    );
    assert!(out.success, "the corrected package must run:\n{}", out.log);
    let last = read_trace(&trace).pop().expect("ace entry trace");
    assert_eq!(last["stage"], "completed", "{last}");
    let ev: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&evidence).expect("evidence json")).unwrap();
    assert_eq!(ev["frames"][0]["texts"][0], "Value: 42", "{ev}");
    let _ = std::fs::remove_dir_all(&root);
}

/// Review follow-ups: case/whitespace variants of `av` are normalized before
/// they become the request identifier, and `-r av` outside `run` is refused
/// by name instead of silently aliasing to vm.
#[test]
fn p005_av_variants_normalized_and_refused_outside_run() {
    let started = Instant::now();
    let tool = prepared_tool();
    let root = stage_counter("variants");
    let trace = root.join("trace.jsonl");
    let evidence = root.join("evidence.json");
    let proj = root.join("examples/ui/002-counter");
    let out = run_cli(
        &proj,
        &["run", "-r", "AV"],
        &[
            ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
            ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
            ("AUTO_UI_EVIDENCE_PATH", evidence.to_str().unwrap()),
            ("AUTO_UI_SCRIPT", "3:close"),
            ("AUTO_UI_HOLD_MS", "8000"),
            ("AUTO_UI_MIN_FRAMES", "2"),
        ],
        None,
    );
    assert!(
        out.success,
        "`auto run -r AV` must run:
{}",
        out.log
    );
    assert!(
        !out.log.contains("predates PLAN-005 AV support"),
        "a case variant must not be misreported as an old tool:
{}",
        out.log
    );
    let last = read_trace(&trace).pop().expect("ace entry trace");
    assert_eq!(
        (last["lane"].as_str(), last["stage"].as_str()),
        (Some("single_file"), Some("completed")),
        "{last}"
    );

    for args in [["build", "-r", "av"], ["gen", "-r", "av"]] {
        let out = run_cli(
            &proj,
            &args,
            &[("AUTO_UI_TOOL_BIN", tool.to_str().unwrap())],
            None,
        );
        assert!(
            !out.success,
            "{args:?} must be refused:
{}",
            out.log
        );
        assert!(
            out.log.contains("Unknown render target") && out.log.contains("只服务 `auto run`"),
            "{args:?} must refuse `-r av` by name:
{}",
            out.log
        );
    }
    report(
        "p005_av_variants_normalized_and_refused_outside_run",
        started.elapsed(),
    );
}

#[test]
fn p099_help_mentions_av_window() {
    let started = Instant::now();
    let out = run_cli(&scratch("p099-help"), &["run", "--help"], &[], None);
    report("p099_help_mentions_av_window", started.elapsed());
    assert!(out.success, "{}", out.log);
    assert!(
        out.log.contains("--av-window"),
        "`--av-window` must be discoverable in `auto run --help`:\n{}",
        out.log
    );
}

#[test]
fn p099_av_window_refuses_non_av_duplicate_unknown_and_conflicts() {
    let started = Instant::now();
    let root = scratch("p099-refusals");
    let missing = root.join("no-such-tool");
    let missing = missing.to_str().unwrap();
    let demo = fixture();
    let demo_str = demo.to_str().unwrap();

    let cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec!["run", "-d", demo_str, "-r", "rs", "--av-window", "rq"],
            "invalid-render",
        ),
        (
            vec!["run", "-d", demo_str, "-r", "vue", "--av-window", "rq"],
            "invalid-render",
        ),
        (
            vec!["run", "-d", demo_str, "--av-window", "rq"],
            "invalid-render",
        ),
        (
            vec!["run", "-d", demo_str, "-r", "av", "--av-window", "bogus"],
            "invalid-mode",
        ),
        (
            vec!["run", "-d", demo_str, "-r", "av", "--av-window", ""],
            "invalid-mode",
        ),
        (
            vec![
                "run",
                "-d",
                demo_str,
                "-r",
                "av",
                "--av-window",
                "independent",
                "--av-window",
                "rq",
            ],
            "duplicate-flag",
        ),
        (
            vec!["run", "-d", demo_str, "-r", "av", "-q", "--av-window", "rq"],
            "conflicting-flag",
        ),
        (
            vec![
                "run",
                "-d",
                demo_str,
                "-r",
                "av",
                "--desktop-endpoint",
                "pipe://test",
                "--av-window",
                "rq",
            ],
            "conflicting-flag",
        ),
        (
            vec!["run", "-d", demo_str, "-r", "av", "--", "--av-window", "rq"],
            "passthrough-disallowed",
        ),
    ];

    for (args, needle) in cases {
        let out = run_cli(&root, &args, &[("AUTO_UI_TOOL_BIN", missing)], None);
        assert!(!out.success, "{args:?} must fail:\n{}", out.log);
        assert!(
            out.log.contains(needle),
            "{args:?} must contain `{needle}`:\n{}",
            out.log
        );
        assert!(
            !out.log.contains("discovery failed"),
            "{args:?} must be refused before tool discovery:\n{}",
            out.log
        );
    }

    report(
        "p099_av_window_refuses_non_av_duplicate_unknown_and_conflicts",
        started.elapsed(),
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(not(target_os = "linux"))]
#[test]
fn p099_av_window_refused_on_windows_before_tool_spawn() {
    let started = Instant::now();
    let root = scratch("p099-win-refusal");
    let missing = root.join("no-such-tool.exe");
    let missing = missing.to_str().unwrap();
    let demo = fixture();
    let demo_str = demo.to_str().unwrap();

    for mode in ["independent", "rq"] {
        let args = ["run", "-d", demo_str, "-r", "av", "--av-window", mode];
        let out = run_cli(&root, &args, &[("AUTO_UI_TOOL_BIN", missing)], None);
        assert!(!out.success, "{args:?} must fail on Windows:\n{}", out.log);
        assert!(
            out.log.contains("unsupported-platform"),
            "{args:?} must report unsupported-platform on Windows:\n{}",
            out.log
        );
        assert!(
            !out.log.contains("discovery failed"),
            "{args:?} must fail before tool discovery:\n{}",
            out.log
        );
    }

    report(
        "p099_av_window_refused_on_windows_before_tool_spawn",
        started.elapsed(),
    );
    let _ = std::fs::remove_dir_all(&root);
}

// PLAN-009 (MAN-009): public `--av-window` routing through the real tool on
// Linux. The positive rq cases need a live RQHost: the prepared tool's own
// `rqhost` subcommand is the host binary (no build happens inside a test).
#[cfg(target_os = "linux")]
mod plan009_rq {
    use super::*;
    use std::os::unix::net::UnixStream;

    /// A per-test well-known name, so no other session's host is adopted.
    fn pipe(tag: &str) -> String {
        format!("p009-{tag}-{}", std::process::id())
    }

    fn sock(name: &str) -> PathBuf {
        let run = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        run.join("autoos-rq").join(format!("{name}.sock"))
    }

    fn listening(name: &str) -> bool {
        UnixStream::connect(sock(name)).is_ok()
    }

    fn rq_dir() -> PathBuf {
        sock("x").parent().unwrap().to_path_buf()
    }

    /// Remove this pipe's socket and lock files. The host reclaims a stale
    /// socket lazily on its next start instead of unlinking it on exit, so a
    /// test that owns a pipe removes its own files.
    fn remove_sock_files(name: &str) {
        let Ok(entries) = std::fs::read_dir(rq_dir()) else {
            return;
        };
        for entry in entries.flatten() {
            // `{name}.sock`, `{name}-lock.lock`, `{name}-app-<n>.sock` and
            // nothing else: a plain prefix would also match a longer pipe
            // name that merely starts with this one.
            let is_ours = entry.file_name().to_str().is_some_and(|file| {
                file.strip_prefix(name).is_some_and(|rest| {
                    rest == ".sock"
                        || rest == "-lock.lock"
                        || rest.strip_prefix("-app-").is_some_and(|tail| {
                            tail.strip_suffix(".sock").is_some_and(|n| {
                                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                            })
                        })
                })
            });
            if is_ours {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// The test's standalone RQHost. A failing assertion must not leave the
    /// host process or its socket files behind, so the owner kills and reaps
    /// it on every exit path.
    struct Host {
        child: std::process::Child,
        name: String,
    }

    impl Host {
        fn kill(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            self.kill();
            remove_sock_files(&self.name);
        }
    }

    /// Start the standalone RQHost and wait for its listener.
    fn spawn_host(tool: &Path, name: &str) -> Host {
        let mut child = Command::new(tool)
            .args(["rqhost", "--pipe", name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn rqhost");
        let mut host = Host {
            child,
            name: name.to_string(),
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !listening(name) {
            assert!(
                host.child.try_wait().expect("wait rqhost").is_none(),
                "rqhost exited"
            );
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(
            listening(name),
            "rqhost `{name}` never listened at {}",
            sock(name).display()
        );
        host
    }

    fn history(root: &Path) -> Vec<String> {
        let ev: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("evidence.json")).expect("evidence json"),
        )
        .unwrap();
        assert_eq!(ev["engine"], "av", "{ev}");
        assert_eq!(ev["errors"].as_array().map(Vec::len), Some(0), "{ev}");
        ev["sessions"][0]["text_history"]
            .as_array()
            .expect("text_history")
            .iter()
            .map(|row| row[0].as_str().unwrap().to_string())
            .collect()
    }

    fn counter(tag: &str) -> (PathBuf, PathBuf) {
        let root = stage_counter(tag);
        let proj = root.join("examples/ui/002-counter");
        (root, proj)
    }

    /// `--av-window independent` names the local Iced window in the CLI and
    /// the forwarded mode reaches the tool: two clicks drive 0→1→2.
    #[test]
    fn p009_av_window_independent_explicit_reaches_handler() {
        let started = Instant::now();
        let tool = prepared_tool();
        let (root, proj) = counter("p009-ind");
        let trace = root.join("trace.jsonl");
        let out = run_cli(
            &proj,
            &["run", "-r", "av", "--av-window", "independent"],
            &[
                ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
                ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
                (
                    "AUTO_UI_EVIDENCE_PATH",
                    root.join("evidence.json").to_str().unwrap(),
                ),
                ("AUTO_UI_SCRIPT", "3:click:0:2,5:click:0:2,7:close"),
                ("AUTO_UI_HOLD_MS", "8000"),
                ("AUTO_UI_MIN_FRAMES", "4"),
            ],
            None,
        );
        report(
            "p009_av_window_independent_explicit_reaches_handler",
            started.elapsed(),
        );
        assert!(
            out.success,
            "`auto run -r av --av-window independent` failed:\n{}",
            out.log
        );
        assert!(
            out.log
                .contains("local Iced window (--av-window independent)")
                && out.log.contains("av_window=independent"),
            "the CLI must name the explicit independent window and forward it:\n{}",
            out.log
        );
        let last = read_trace(&trace).pop().expect("ace entry trace");
        assert_eq!(
            (last["lane"].as_str(), last["stage"].as_str()),
            (Some("single_file"), Some("completed")),
            "{last}"
        );
        assert_eq!(history(&root), ["Counter: 0", "Counter: 1", "Counter: 2"]);
    }

    /// No host at the well-known name: `--av-window rq` is a named refusal
    /// after the adopt budget. It never opens a local window instead.
    #[test]
    fn p009_av_window_rq_without_host_is_named_refusal() {
        let started = Instant::now();
        let tool = prepared_tool();
        let (root, proj) = counter("p009-nohost");
        let name = pipe("nohost");
        let trace = root.join("trace.jsonl");
        let out = run_cli(
            &proj,
            &["run", "-r", "av", "--av-window", "rq"],
            &[
                ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
                ("AUTO_RQHOST_WELLKNOWN", &name),
                ("AUTO_UI_ACE_ENTRY_TRACE", trace.to_str().unwrap()),
                (
                    "AUTO_UI_EVIDENCE_PATH",
                    root.join("evidence.json").to_str().unwrap(),
                ),
                ("AUTO_UI_SCRIPT", "3:click:0:2,7:close"),
            ],
            None,
        );
        report(
            "p009_av_window_rq_without_host_is_named_refusal",
            started.elapsed(),
        );
        assert!(!out.success, "a missing host must fail:\n{}", out.log);
        assert!(
            out.log.contains("standalone RQHost (--av-window rq)")
                && out.log.contains("av_window=rq")
                && out.log.contains("rqhost 采纳失败"),
            "the missing host must be the named failure:\n{}",
            out.log
        );
        assert!(
            !out.log.contains("local Iced window")
                && !out.log.contains("[tool] run av -> Completed"),
            "`rq` must not fall back to the local window or report success:\n{}",
            out.log
        );
        let last = read_trace(&trace).pop().expect("ace entry trace");
        assert_eq!(last["stage"], "failed", "{last}");
        assert!(
            !listening(&name),
            "no host may have been created for `{name}`"
        );
        // The failed attempt still leaves an evidence record: it must hold
        // the untouched initial state, never a dispatched click.
        assert_eq!(
            history(&root),
            ["Counter: 0"],
            "no click may run without a host"
        );
    }

    /// With a live standalone RQHost, two instances adopt it and count
    /// independently (a reaches 2, b reaches 1); losing the host ends the
    /// client with `HostLost`, and the listener is gone.
    #[test]
    fn p009_av_window_rq_reaches_handlers_and_exits_on_host_loss() {
        let started = Instant::now();
        let tool = prepared_tool();
        let (root, proj) = counter("p009-rq");
        let name = pipe("rq");
        let mut host = spawn_host(&tool, &name);
        let evidence = root.join("evidence.json");
        let trace = root.join("trace.jsonl");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_auto"));
        cmd.args(["run", "-r", "av", "--av-window", "rq"])
            .current_dir(&proj)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for key in CLEAR_ENV {
            cmd.env_remove(key);
        }
        cmd.env("AUTO_UI_TOOL_BIN", &tool)
            .env("AUTO_RQHOST_WELLKNOWN", &name)
            .env("AUTO_UI_ACE_ENTRY_TRACE", &trace)
            .env("AUTO_UI_EVIDENCE_PATH", &evidence)
            // "+" , "+" on instance a; "+" on instance b.
            .env(
                "AUTO_UI_SCRIPT",
                "3:click:0:2,5:click:0:2,7:click:1:2,9:close",
            )
            .env("AUTO_UI_INSTANCES", "2")
            .env("AUTO_UI_HOLD_MS", "8000")
            .env("AUTO_UI_MIN_FRAMES", "4");
        let mut child = cmd.spawn().expect("spawn auto");
        let reader = |stream: Box<dyn std::io::Read + Send>, log: Arc<Mutex<String>>| {
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    log.lock().unwrap().push_str(&line);
                    log.lock().unwrap().push('\n');
                }
            })
        };
        let log = Arc::new(Mutex::new(String::new()));
        let readers = [
            reader(Box::new(child.stdout.take().unwrap()), Arc::clone(&log)),
            reader(Box::new(child.stderr.take().unwrap()), Arc::clone(&log)),
        ];
        // The script settles well before the adopt budget; the evidence file
        // is written once it does.
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !evidence.is_file() {
            assert!(
                child.try_wait().expect("wait auto").is_none(),
                "the client exited before the handlers ran:\n{}",
                log.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(
            evidence.is_file(),
            "the script never settled:\n{}",
            log.lock().unwrap()
        );
        let history = history(&root);
        // Rows alternate by instance: a=0, b=0, a=1, a=2, b=1.
        assert_eq!(
            history,
            [
                "Counter: 0",
                "Counter: 0",
                "Counter: 1",
                "Counter: 2",
                "Counter: 1"
            ],
            "instance a must reach 2 and instance b 1"
        );
        host.kill();
        let status = loop {
            if let Some(status) = child.try_wait().expect("wait auto") {
                break status;
            }
            if Instant::now() >= deadline + Duration::from_secs(4) {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "the client must exit once its host is gone:\n{}",
                    log.lock().unwrap()
                );
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        for reader in readers {
            let _ = reader.join();
        }
        report(
            "p009_av_window_rq_reaches_handlers_and_exits_on_host_loss",
            started.elapsed(),
        );
        let log = log.lock().unwrap().clone();
        assert!(status.success(), "host loss must be a clean exit:\n{log}");
        assert!(
            log.contains("exit=HostLost") && log.contains("[tool] run av -> Completed"),
            "the client must report the lost host:\n{log}"
        );
        assert!(!listening(&name), "the listener must be gone with its host");
    }

    /// Two independent local windows count independently through the same
    /// public entry: instance a reaches 2, instance b reaches 1.
    #[test]
    fn p009_av_dual_independent_instances_count_independently() {
        let started = Instant::now();
        let tool = prepared_tool();
        let (root, proj) = counter("p009-pair");
        let out = run_cli(
            &proj,
            &["run", "-r", "av"],
            &[
                ("AUTO_UI_TOOL_BIN", tool.to_str().unwrap()),
                (
                    "AUTO_UI_EVIDENCE_PATH",
                    root.join("evidence.json").to_str().unwrap(),
                ),
                (
                    "AUTO_UI_SCRIPT",
                    "3:click:0:2,5:click:0:2,7:click:1:2,9:close",
                ),
                ("AUTO_UI_INSTANCES", "2"),
                ("AUTO_UI_HOLD_MS", "8000"),
                ("AUTO_UI_MIN_FRAMES", "4"),
            ],
            None,
        );
        report(
            "p009_av_dual_independent_instances_count_independently",
            started.elapsed(),
        );
        assert!(out.success, "the dual independent run failed:\n{}", out.log);
        assert_eq!(
            history(&root),
            [
                "Counter: 0",
                "Counter: 0",
                "Counter: 1",
                "Counter: 2",
                "Counter: 1"
            ],
            "instance a must reach 2 and instance b 1"
        );
    }
}
