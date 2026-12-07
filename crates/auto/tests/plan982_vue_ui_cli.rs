//! PLAN-982 / PLAN-1072 (`V-UI-CLI-WEB` / `AC-UI-CLI`):
//! Real Vue Web CLI acceptance over unmodified 1072 examples (`002-counter`,
//! `005-login`, `010-contact-form`).
//!
//! Covers:
//! 1. `auto gen` -> clean-dir `auto build` (real `pnpm install` + `vue-tsc && vite build`)
//!    for `002-counter`, `005-login`, and `010-contact-form` under
//!    `AUTO_ACE_CANDIDATE=1` (verifies CLI auto-propagates `AUTO_UI_ACE_VUE=1`
//!    without manual env export, produces ACE lane `App.vue` + `a2x_rt.mjs`,
//!    and bundles `dist/index.html` + `dist/assets/*.js`).
//! 2. `auto run` (without `--render vue`, resolved from unmodified `pac.at`
//!    `render: "vue"`) on `005-login` and `010-contact-form` -> real Vite dev
//!    server + Playwright browser verification of state/events/v-for/zero page
//!    errors + clean process-tree teardown.
//! 3. Error preservation & recovery: corrupting `src/front/app.at` makes
//!    `auto gen` fail non-zero while preserving `App.vue` and `a2x_rt.mjs`
//!    byte-for-byte; restoring valid source recovers cleanly.

#![cfg(feature = "ace-candidate")]

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn locate_auto_ui_root() -> PathBuf {
    if let Some(root) = std::env::var_os("AUTO_UI_ROOT") {
        let p = PathBuf::from(root);
        if p.join("examples/ui/005-login").is_dir() {
            return p;
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    for base in [
        manifest.join("../../../auto-ui"),
        PathBuf::from("D:/autostack/auto-ui"),
    ] {
        if base.join("examples/ui/005-login").is_dir() {
            return base;
        }
    }
    panic!("cannot locate auto-ui checkout (set AUTO_UI_ROOT)");
}

fn locate_ace_ui_tool() -> PathBuf {
    if let Some(p) = std::env::var_os("AUTO_UI_TOOL_BIN") {
        let p = PathBuf::from(p);
        assert!(
            p.is_file(),
            "AUTO_UI_TOOL_BIN does not exist: {}",
            p.display()
        );
        return p;
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let exe = if cfg!(windows) {
        "auto-ui-tool.exe"
    } else {
        "auto-ui-tool"
    };
    for cand in [
        manifest.join("../../../auto-ui/target/debug").join(exe),
        PathBuf::from("D:/autostack/auto-ui/target/debug").join(exe),
    ] {
        if cand.is_file() {
            return cand;
        }
    }
    panic!(
        "auto-ui-tool not found; build with `cargo build -p auto-ui-tools --bin auto-ui-tool --features ace-vue` or set AUTO_UI_TOOL_BIN"
    );
}

fn copy_tree(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("mkdir dst");
    for entry in std::fs::read_dir(src).expect("readdir").flatten() {
        let from = entry.path();
        let name = entry.file_name();
        if name == "gen" || name == "target" || name == "node_modules" {
            continue;
        }
        let to = dst.join(&name);
        if from.is_dir() {
            copy_tree(&from, &to);
        } else {
            std::fs::copy(&from, &to).expect("copy file");
        }
    }
}

fn stage_examples(tag: &str, names: &[&str]) -> PathBuf {
    let ui_root = locate_auto_ui_root();
    let root = std::env::temp_dir().join(format!(
        "p982-vue-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    copy_tree(
        &ui_root.join("packages/themes"),
        &root.join("packages/themes"),
    );
    for name in names {
        copy_tree(
            &ui_root.join("examples/ui").join(name),
            &root.join("examples/ui").join(name),
        );
    }
    root
}

fn run_cli(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_auto"));
    cmd.args(args)
        .current_dir(dir)
        .env_remove("AUTO_ACE_CANDIDATE")
        .env_remove("AUTO_UI_ACE_VUE")
        .env_remove("AUTO_UI_ENGINE");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn auto");
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), log)
}

fn http_ready(port: u16) -> bool {
    use std::io::{Read, Write};
    let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let mut buf = [0u8; 64];
    matches!(stream.read(&mut buf), Ok(n) if n > 0 && std::str::from_utf8(&buf[..n]).unwrap_or("").contains("200"))
}

struct TreeGuard(Child);
impl Drop for TreeGuard {
    fn drop(&mut self) {
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &self.0.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = self.0.wait();
    }
}

#[test]
fn p982_vue_cli_002_005_010_gen_and_cold_build() {
    let tool = locate_ace_ui_tool();
    let tool_str = tool.to_str().unwrap();
    let root = stage_examples(
        "gen-build",
        &["002-counter", "005-login", "010-contact-form"],
    );

    for (ex, expected_rt_symbol) in [
        ("002-counter", "a2x_add"),
        ("005-login", "a2x_str_eq"),
        ("010-contact-form", "a2x_str_clone"),
    ] {
        let proj = root.join("examples/ui").join(ex);

        // 1. `auto gen` with AUTO_ACE_CANDIDATE=1 (without manually exporting AUTO_UI_ACE_VUE)
        let (gen_ok, gen_log) = run_cli(
            &proj,
            &["gen"],
            &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
        );
        assert!(gen_ok, "{ex} auto gen failed:\n{gen_log}");
        assert!(
            gen_log.contains("ACE vue lane: AUTO_UI_ACE_VUE=1"),
            "{ex} candidate gen must auto-propagate AUTO_UI_ACE_VUE=1:\n{gen_log}"
        );
        let vue_src = proj.join("gen/front/vue/src");
        let app_vue = std::fs::read_to_string(vue_src.join("App.vue")).expect("App.vue");
        assert!(
            app_vue.contains("from \"./a2x_rt.mjs\"") && app_vue.contains(expected_rt_symbol),
            "{ex} gen App.vue missing ACE lane markers"
        );
        assert!(vue_src.join("a2x_rt.mjs").is_file());

        // 2. Clean-dir `auto build` (real pnpm install + vue-tsc && vite build)
        std::fs::remove_dir_all(proj.join("gen")).expect("clean gen before cold build");
        let (build_ok, build_log) = run_cli(
            &proj,
            &["build"],
            &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
        );
        assert!(build_ok, "{ex} auto build failed:\n{build_log}");
        assert!(
            build_log.contains("ACE vue lane: AUTO_UI_ACE_VUE=1"),
            "{ex} candidate build must auto-propagate AUTO_UI_ACE_VUE=1:\n{build_log}"
        );
        let app_vue_after = std::fs::read_to_string(vue_src.join("App.vue")).expect("App.vue");
        assert!(
            app_vue_after.contains("from \"./a2x_rt.mjs\"")
                && app_vue_after.contains(expected_rt_symbol),
            "{ex} post-build App.vue missing ACE lane markers"
        );
        let dist = proj.join("gen/front/vue/dist");
        assert!(
            dist.join("index.html").is_file(),
            "{ex} missing dist/index.html"
        );
        let has_js = std::fs::read_dir(dist.join("assets"))
            .expect("dist/assets")
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "js"));
        assert!(has_js, "{ex} missing bundled JS in dist/assets");
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn p982_vue_cli_005_and_010_real_browser_run() {
    let tool = locate_ace_ui_tool();
    let tool_str = tool.to_str().unwrap();
    let root = stage_examples("browser", &["005-login", "010-contact-form"]);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plan982_vue_real_browser.mjs");

    for (idx, (ex, kind)) in [("005-login", "005"), ("010-contact-form", "010")]
        .into_iter()
        .enumerate()
    {
        let proj = root.join("examples/ui").join(ex);
        let port = 3400 + ((std::process::id() as u16) % 1500) + (idx as u16 * 17);
        let port_arg = port.to_string();

        // Launch `auto run` WITHOUT `--render vue` (resolved from pac.at `render: "vue"`)
        let mut child = Command::new(env!("CARGO_BIN_EXE_auto"))
            .args(["run", "--front-port", &port_arg])
            .current_dir(&proj)
            .env_remove("AUTO_UI_ACE_VUE")
            .env("AUTO_ACE_CANDIDATE", "1")
            .env("AUTO_UI_TOOL_BIN", tool_str)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn auto run");

        let mut child_stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let drain_out = std::thread::spawn(move || {
            let mut s = String::new();
            for line in std::io::BufReader::new(stdout).lines().flatten() {
                s.push_str(&line);
                s.push('\n');
            }
            s
        });
        let drain_err = std::thread::spawn(move || {
            let mut s = String::new();
            for line in std::io::BufReader::new(stderr).lines().flatten() {
                s.push_str(&line);
                s.push('\n');
            }
            s
        });

        let mut guard = TreeGuard(child);
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut ready = false;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = guard.0.try_wait() {
                panic!(
                    "{ex} auto run exited early ({status})\nstdout:\n{}\nstderr:\n{}",
                    drain_out.join().unwrap_or_default(),
                    drain_err.join().unwrap_or_default()
                );
            }
            if http_ready(port) {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        assert!(
            ready,
            "{ex} Vite dev server not ready on port {port} within 180s"
        );

        // Verify ACE lane artifacts on disk
        let app_vue = std::fs::read_to_string(proj.join("gen/front/vue/src/App.vue")).unwrap();
        assert!(app_vue.contains("from \"./a2x_rt.mjs\""));
        assert!(proj.join("gen/front/vue/src/a2x_rt.mjs").is_file());

        // Real Playwright browser run against Vite dev server
        let url = format!("http://127.0.0.1:{port}/");
        let pw = Command::new("node")
            .arg(&script)
            .arg(kind)
            .arg(&url)
            .output()
            .expect("spawn node playwright");
        let pw_out = format!(
            "{}{}",
            String::from_utf8_lossy(&pw.stdout),
            String::from_utf8_lossy(&pw.stderr)
        );
        // Graceful shutdown via stdin `q\n` + EOF (Vite interactive quit -> auto-ui-tool -> auto CLI)
        if let Some(mut stdin) = child_stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
            drop(stdin);
        }
        let stop_deadline = Instant::now() + Duration::from_secs(15);
        let mut clean_exit = None;
        while Instant::now() < stop_deadline {
            if let Ok(Some(status)) = guard.0.try_wait() {
                clean_exit = Some(status);
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        drop(guard);
        // Verify no orphaned dev server remains bound on the port.
        let port_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < port_deadline && http_ready(port) {
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            !http_ready(port),
            "{ex} dev server port {port} still listening after shutdown"
        );
        if let Some(status) = clean_exit {
            assert!(
                status.success(),
                "{ex} graceful `q` shutdown exited non-zero: {status}"
            );
        }
        assert!(
            pw.status.success() && pw_out.contains(&format!("P982-VUE-BROWSER-OK {kind}")),
            "{ex} Playwright browser check failed:\n{pw_out}"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn p982_vue_cli_bad_source_preserves_old_artifacts_and_recovers() {
    let tool = locate_ace_ui_tool();
    let tool_str = tool.to_str().unwrap();
    let root = stage_examples("recovery", &["005-login"]);
    struct DirCleanup(PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = DirCleanup(root.clone());
    let proj = root.join("examples/ui/005-login");

    let (ok, log) = run_cli(
        &proj,
        &["gen"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(ok, "initial vue gen failed:\n{log}");

    let app_vue_path = proj.join("gen/front/vue/src/App.vue");
    let rt_path = proj.join("gen/front/vue/src/a2x_rt.mjs");
    let orig_vue = std::fs::read(&app_vue_path).unwrap();
    let orig_rt = std::fs::read(&rt_path).unwrap();

    // 1. Corrupt app.at with syntax error -> `auto build --gen-only` (strict by default)
    //    must fail non-zero with diagnostic naming app.at AND preserve App.vue + a2x_rt.mjs.
    let app_at = proj.join("src/front/app.at");
    let orig_app = std::fs::read_to_string(&app_at).unwrap();
    std::fs::write(&app_at, "widget Broken { model { var x = @@@ }\n").unwrap();

    let (bad_ok, bad_log) = run_cli(
        &proj,
        &["build", "--gen-only"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(
        !bad_ok,
        "corrupt app.at build --gen-only must fail:\n{bad_log}"
    );
    assert!(
        bad_log.contains("app.at")
            && (bad_log.contains("line")
                || bad_log.contains("syntax")
                || bad_log.contains("parse")
                || bad_log.contains("Failed")
                || bad_log.contains("error")),
        "bad-source diagnostic must identify source file/error:\n{bad_log}"
    );
    assert_eq!(std::fs::read(&app_vue_path).unwrap(), orig_vue);
    assert_eq!(std::fs::read(&rt_path).unwrap(), orig_rt);

    // 2. ACE semantic error on a known line (referencing undeclared field inside handler)
    //    -> ACE Vue lane must fail closed with named diagnostic + preserve old artifacts.
    std::fs::write(
        &app_at,
        "widget App {\n    msg { Go }\n    model { var count int = 0 }\n    view { button \"Go\" { onclick: Go } }\n    on Go { .nonexistent_field += 1 }\n}\n",
    )
    .unwrap();
    let (sem_ok, sem_log) = run_cli(
        &proj,
        &["build", "--gen-only"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(!sem_ok, "ACE semantic error must fail closed:\n{sem_log}");
    assert!(
        sem_log.contains("nonexistent_field")
            || sem_log.contains("source.undefined")
            || sem_log.contains("ace.vue-lane")
            || sem_log.contains("app.at"),
        "ACE semantic diagnostic must name the offending field/code:\n{sem_log}"
    );
    assert_eq!(std::fs::read(&app_vue_path).unwrap(), orig_vue);
    assert_eq!(std::fs::read(&rt_path).unwrap(), orig_rt);

    // 3. Restore valid source -> recovery succeeds
    std::fs::write(&app_at, &orig_app).unwrap();
    let (rec_ok, rec_log) = run_cli(
        &proj,
        &["build", "--gen-only"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(rec_ok, "recovery vue build --gen-only failed:\n{rec_log}");
}

#[cfg(windows)]
#[test]
fn p1275_windows_vue_retired_knobs_refused() {
    let root = stage_examples("p1275-neg", &["005-login"]);
    let proj = root.join("examples/ui/005-login");

    let out_vue_0 = Command::new(env!("CARGO_BIN_EXE_auto"))
        .args(["build", "-r", "vue"])
        .current_dir(&proj)
        .env("AUTO_UI_ACE_VUE", "0")
        .env_remove("AUTO_ACE_CANDIDATE")
        .output()
        .expect("spawn auto build");
    assert!(!out_vue_0.status.success(), "AUTO_UI_ACE_VUE=0 must fail");
    let log_vue_0 = format!(
        "{}{}",
        String::from_utf8_lossy(&out_vue_0.stdout),
        String::from_utf8_lossy(&out_vue_0.stderr)
    );
    assert!(
        log_vue_0.contains("ace.vue/legacy-retired"),
        "expected ace.vue/legacy-retired, got:\n{log_vue_0}"
    );

    let out_cand_0 = Command::new(env!("CARGO_BIN_EXE_auto"))
        .args(["build", "-r", "vue"])
        .current_dir(&proj)
        .env("AUTO_ACE_CANDIDATE", "0")
        .env_remove("AUTO_UI_ACE_VUE")
        .output()
        .expect("spawn auto build");
    assert!(
        !out_cand_0.status.success(),
        "AUTO_ACE_CANDIDATE=0 must fail"
    );
    let log_cand_0 = format!(
        "{}{}",
        String::from_utf8_lossy(&out_cand_0.stdout),
        String::from_utf8_lossy(&out_cand_0.stderr)
    );
    assert!(
        log_cand_0.contains("ace.engine/legacy-retired"),
        "expected ace.engine/legacy-retired, got:\n{log_cand_0}"
    );
}
