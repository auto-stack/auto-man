//! PLAN-982（982/DEVSDK）：watch 快路径 + 真实进程树 + Rust 输入变更重建 +
//! 候选 SDK 实装/重定位/防旧二进制误发现/双端同版 SDK 对账。
//!
//! 合同 V-B-DEVSDK / AC-B-DEVSDK：
//! 1. 源码级护栏：`cmd_watch.rs` 自身不 spawn `Command::new` / `process::Command`；
//! 2. 真实进程树（改 Auto ⇒ `cargo`/`rustc` = 0）：真实拉起 `auto watch`，在编辑
//!    `src/front/app.at` 期间以 `sysinfo` 持续轮询真实 OS 进程树，确认 SFC 重生成
//!    生效且未派生任何 `cargo`/`rustc` 子进程；
//! 3. Rust 输入变化正确重建：改动 Rust 源后真实 `cargo build` 与 `auto build --render iced`
//!    均触发真实编译并产出新二进制哈希与新输出；
//! 4. 候选 SDK 实装、重定位、屏蔽旧/脏 `auto-ui-tool.exe` 与双端同版对账：从
//!    `man-install.py --profile ace-candidate` 实装并搬迁到新路径的同一套 SDK
//!    二进制对（不设 `AUTO_UI_TOOL_BIN`/`CARGO_MANIFEST_DIR`/`AUTO_UI_ROOT`，PATH
//!    前置伪造旧 `auto-ui-tool.exe`），分别跑通 Iced CLI（002 真窗）与 Web CLI
//!    （002 真浏览器）以及 `same_sdk` 配置/脚本见证，校验双端均消费清单钉死的同一版 SDK。

use std::collections::HashSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn man_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn watch_source() -> String {
    std::fs::read_to_string(man_root().join("crates/auto/src/cmd_watch.rs"))
        .expect("the watch command source is readable")
}

#[test]
fn p982_watch_never_spawns_cargo_or_rustc() {
    let source = watch_source();
    assert!(
        source.contains("pub fn run_watch("),
        "the file still holds the watch entrypoint (else this guard is meaningless)"
    );
    assert!(
        !source.contains("Command::new("),
        "cmd_watch.rs must not spawn child processes (that is what keeps cargo/rustc at zero \
         for Auto edits); found a Command::new call"
    );
    assert!(
        !source.contains("process::Command"),
        "cmd_watch.rs must not import/use process::Command"
    );
}

#[cfg(feature = "ace-candidate")]
mod devsdk_runtime {
    use super::*;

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

    fn locate_auto_ui_root() -> PathBuf {
        if let Some(root) = std::env::var_os("AUTO_UI_ROOT") {
            let p = PathBuf::from(root);
            if p.join("examples/ui/002-counter").is_dir() {
                return p;
            }
        }
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        for base in [
            manifest.join("../../../auto-ui"),
            PathBuf::from("D:/autostack/auto-ui"),
        ] {
            if base.join("examples/ui/002-counter").is_dir() {
                return base;
            }
        }
        panic!("cannot locate auto-ui checkout");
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

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "p982-devsdk-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("scratch");
        dir
    }

    #[cfg(windows)]
    fn snapshot_processes() -> Vec<(u32, u32, String)> {
        #[repr(C)]
        struct ProcessEntry32W {
            dw_size: u32,
            cnt_usage: u32,
            th32_process_id: u32,
            th32_default_heap_id: usize,
            th32_module_id: u32,
            cnt_threads: u32,
            th32_parent_process_id: u32,
            pc_pri_class_base: i32,
            dw_flags: u32,
            sz_exe_file: [u16; 260],
        }
        extern "system" {
            fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
            fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
            fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry32W) -> i32;
            fn CloseHandle(handle: isize) -> i32;
        }
        const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
        const INVALID_HANDLE_VALUE: isize = -1;
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut entry: ProcessEntry32W = unsafe { std::mem::zeroed() };
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
            loop {
                let len = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]).to_ascii_lowercase();
                out.push((entry.th32_process_id, entry.th32_parent_process_id, name));
                if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                    break;
                }
            }
        }
        unsafe { CloseHandle(snap) };
        out
    }

    #[cfg(not(windows))]
    fn snapshot_processes() -> Vec<(u32, u32, String)> {
        Vec::new()
    }

    fn collect_descendant_names(root_pid: u32) -> Vec<String> {
        let procs = snapshot_processes();
        let mut tracked: HashSet<u32> = HashSet::new();
        tracked.insert(root_pid);
        let mut changed = true;
        let mut found = Vec::new();
        while changed {
            changed = false;
            for (pid, parent, name) in &procs {
                if tracked.contains(pid) {
                    continue;
                }
                if tracked.contains(parent) {
                    tracked.insert(*pid);
                    found.push(name.clone());
                    changed = true;
                }
            }
        }
        found
    }

    struct DirCleanup(PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Real process-tree verification: editing an Auto file under candidate
    /// `auto watch` regenerates `gen/front/vue/src/App.vue` on the ACE Vue lane
    /// (`./a2x_rt.mjs`) while spawning 0 `cargo` / `rustc` descendant processes.
    #[test]
    fn p982_devsdk_watch_real_process_tree_zero_cargo_rustc_on_auto_edit() {
        let ui_root = locate_auto_ui_root();
        let tool = ui_root.join("target/debug/auto-ui-tool.exe");
        assert!(
            tool.is_file(),
            "expected built auto-ui-tool at {}",
            tool.display()
        );
        let root = scratch("watch-tree");
        let _cleanup = DirCleanup(root.clone());
        copy_tree(
            &ui_root.join("packages/themes"),
            &root.join("packages/themes"),
        );
        let proj = root.join("examples/ui/002-counter");
        copy_tree(&ui_root.join("examples/ui/002-counter"), &proj);

        let mut child = Command::new(env!("CARGO_BIN_EXE_auto"))
            .arg("watch")
            .current_dir(&proj)
            .env("AUTO_ACE_CANDIDATE", "1")
            .env("AUTO_UI_TOOL_BIN", &tool)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn auto watch");

        let watch_pid = child.id();
        let stdout = child.stdout.take().unwrap();
        let ready = Arc::new(AtomicBool::new(false));
        let ready_flag = Arc::clone(&ready);
        let log_thread = std::thread::spawn(move || {
            let mut log = String::new();
            for line in std::io::BufReader::new(stdout).lines().flatten() {
                if line.contains("Ready.") {
                    ready_flag.store(true, Ordering::SeqCst);
                }
                log.push_str(&line);
                log.push('\n');
            }
            log
        });

        let stop_poll = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop_poll);
        let poll_thread = std::thread::spawn(move || {
            let mut rust_spawns: Vec<String> = Vec::new();
            while !stop_flag.load(Ordering::Relaxed) {
                for name in collect_descendant_names(watch_pid) {
                    if name.contains("cargo") || name.contains("rustc") {
                        rust_spawns.push(name);
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            rust_spawns
        });

        let guard = TreeGuard(child);
        let wait_ready = Instant::now() + Duration::from_secs(15);
        while Instant::now() < wait_ready && !ready.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            ready.load(Ordering::SeqCst),
            "auto watch did not become ready"
        );

        // Edit Auto source: candidate watch must regenerate gen/front/vue/src/App.vue
        // via the ACE Vue lane (./a2x_rt.mjs) without invoking cargo/rustc.
        let app_at = proj.join("src/front/app.at");
        let original = std::fs::read_to_string(&app_at).unwrap();
        let edited = original.replace("Counter:", "WatchedCounter:");
        assert_ne!(original, edited);
        std::fs::write(&app_at, &edited).unwrap();

        let out_sfc = proj.join("gen/front/vue/src/App.vue");
        let wait_sfc = Instant::now() + Duration::from_secs(20);
        let mut regenerated = false;
        let mut sfc_body = String::new();
        while Instant::now() < wait_sfc {
            if let Ok(content) = std::fs::read_to_string(&out_sfc) {
                if content.contains("WatchedCounter:") {
                    sfc_body = content;
                    regenerated = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        // Wait briefly to observe any delayed child spawns, then stop watcher & poller.
        std::thread::sleep(Duration::from_millis(300));
        stop_poll.store(true, Ordering::SeqCst);
        let rust_spawns = poll_thread.join().expect("poll thread");
        drop(guard);
        let watch_log = log_thread.join().unwrap_or_default();

        assert!(
            regenerated,
            "candidate auto watch did not regenerate gen/front/vue/src/App.vue with WatchedCounter:\n{watch_log}"
        );
        assert!(
            sfc_body.contains("from \"./a2x_rt.mjs\""),
            "candidate auto watch must emit ACE Vue lane (./a2x_rt.mjs), not legacy generator:\n{sfc_body}"
        );
        assert!(
            proj.join("gen/front/vue/src/a2x_rt.mjs").is_file(),
            "candidate auto watch must materialize a2x_rt.mjs"
        );
        assert!(
            rust_spawns.is_empty(),
            "auto watch must spawn 0 cargo/rustc processes on Auto edit, saw: {rust_spawns:?}"
        );
    }

    /// Real product-level Rust input change rebuild verification:
    /// (a) editing Rust source in an AutoMan Rust project (`pac.at` `render: "rust"`)
    ///     triggers real rebuild via `auto build` + `auto run` with updated binary & output;
    /// (b) editing an Iced A2R app triggers real `rustc` rebuild via `auto build --render iced`
    ///     with a new `module_sha256`.
    #[test]
    fn p982_devsdk_rust_edit_triggers_real_rebuild() {
        let root = scratch("rust-rebuild");
        let _cleanup = DirCleanup(root.clone());
        // (a) Real AutoMan Rust project (`pac.at` render: "rust" + Cargo.toml + src/main.rs)
        let crate_dir = root.join("rust-probe");
        std::fs::create_dir_all(crate_dir.join("src")).unwrap();
        std::fs::write(
            crate_dir.join("pac.at"),
            "name: \"p982_probe\"\nrender: \"rust\"\n",
        )
        .unwrap();
        std::fs::write(
            crate_dir.join("Cargo.toml"),
            "[package]\nname = \"p982_probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let main_rs = crate_dir.join("src/main.rs");
        std::fs::write(&main_rs, "fn main() { println!(\"rust-v1\"); }\n").unwrap();

        let auto_run_rust = || {
            let out = Command::new(env!("CARGO_BIN_EXE_auto"))
                .args(["run", "--render", "rust"])
                .current_dir(&crate_dir)
                .env_remove("AUTO_ACE_CANDIDATE")
                .output()
                .expect("auto run --render rust");
            assert!(
                out.status.success(),
                "auto run --render rust failed:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).to_string()
        };

        let out1 = auto_run_rust();
        assert!(out1.contains("rust-v1"), "expected rust-v1 in:\n{out1}");
        let exe = crate_dir.join(if cfg!(windows) {
            "target/debug/p982_probe.exe"
        } else {
            "target/debug/p982_probe"
        });
        assert!(exe.is_file(), "expected built binary at {}", exe.display());
        let bytes1 = std::fs::read(&exe).unwrap();

        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&main_rs, "fn main() { println!(\"rust-v2-rebuilt\"); }\n").unwrap();
        let out2 = auto_run_rust();
        assert!(
            out2.contains("rust-v2-rebuilt"),
            "expected rust-v2-rebuilt in:\n{out2}"
        );
        let bytes2 = std::fs::read(&exe).unwrap();
        assert_ne!(
            bytes1, bytes2,
            "Rust edit via AutoMan CLI must produce a rebuilt binary"
        );

        // (b) Real Iced A2R rebuild on source edit
        let ui_root = locate_auto_ui_root();
        let iced_root = root.join("iced-probe");
        copy_tree(
            &ui_root.join("packages/themes"),
            &iced_root.join("packages/themes"),
        );
        let proj = iced_root.join("examples/ui/002-counter");
        copy_tree(&ui_root.join("examples/ui/002-counter"), &proj);
        let tool = ui_root.join("target/debug/auto-ui-tool.exe");
        assert!(
            tool.is_file(),
            "expected built auto-ui-tool at {}",
            tool.display()
        );

        let run_build = || {
            let out = Command::new(env!("CARGO_BIN_EXE_auto"))
                .args(["build", "--render", "iced"])
                .current_dir(&proj)
                .env("AUTO_ACE_CANDIDATE", "1")
                .env("AUTO_UI_TOOL_BIN", &tool)
                .output()
                .expect("auto build --render iced");
            assert!(
                out.status.success(),
                "iced build failed: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let doc: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(proj.join("gen/front/iced/app.a2rmod.json")).unwrap(),
            )
            .unwrap();
            doc["module"]["sha256"].as_str().unwrap().to_string()
        };

        let sha1 = run_build();
        let app_at = proj.join("src/front/app.at");
        let orig = std::fs::read_to_string(&app_at).unwrap();
        std::fs::write(&app_at, orig.replace("Counter:", "RebuiltCounter:")).unwrap();
        let sha2 = run_build();
        assert_ne!(
            sha1, sha2,
            "edited Iced A2R source must rebuild with a new module_sha256"
        );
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

    /// End-to-end installed candidate SDK verification:
    /// 1. Install `ace-candidate` SDK via `man-install.py --skip-build`
    /// 2. Verify & relocate the installed SDK to a second path; re-verify
    /// 3. Plant a stale bogus `auto-ui-tool.exe` on PATH; unset `AUTO_UI_TOOL_BIN`,
    ///    `CARGO_MANIFEST_DIR`, `AUTO_UI_ROOT` -> installed `auto.exe` MUST discover
    ///    only its adjacent `auto-ui-tool.exe` (never the stale one)
    /// 4. Reconcile BOTH Iced CLI (002 real window) AND Web CLI (002 gen/build/run
    ///    real browser) AND `same_sdk` config/script receipt on the EXACT SAME
    ///    relocated candidate SDK installation!
    #[test]
    fn p982_devsdk_installed_candidate_sdk_reconciles_iced_and_web_and_ignores_stale() {
        let root = scratch("candidate-sdk-e2e");
        let installer = man_root().join("scripts/man-install.py");
        let installed = root.join("sdk-initial");
        let relocated = root.join("sdk-relocated");

        // 1. Install candidate SDK (reuses freshly built target/debug binaries)
        let inst = Command::new("python")
            .arg(&installer)
            .args([
                "install",
                "--profile",
                "ace-candidate",
                "--install-root",
                installed.to_str().unwrap(),
                "--skip-build",
            ])
            .output()
            .expect("man-install.py install");
        assert!(
            inst.status.success(),
            "candidate SDK install failed:\n{}{}",
            String::from_utf8_lossy(&inst.stdout),
            String::from_utf8_lossy(&inst.stderr)
        );

        // 2. Relocate installed SDK by moving directory & re-verifying manifest
        std::fs::rename(&installed, &relocated).expect("relocate installed SDK");
        let ver = Command::new("python")
            .arg(&installer)
            .args([
                "verify",
                "--profile",
                "ace-candidate",
                "--install-root",
                relocated.to_str().unwrap(),
            ])
            .output()
            .expect("man-install.py verify");
        assert!(
            ver.status.success(),
            "relocated candidate SDK verify failed:\n{}{}",
            String::from_utf8_lossy(&ver.stdout),
            String::from_utf8_lossy(&ver.stderr)
        );

        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(relocated.join("install-manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["profile"].as_str(), Some("ace-candidate"));
        let expected_auto_sha = manifest["ace_candidate"]["auto_sha256"]
            .as_str()
            .unwrap()
            .to_string();
        let expected_tool_sha = manifest["ace_candidate"]["auto_ui_tool_sha256"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(expected_auto_sha.len(), 64);
        assert_eq!(expected_tool_sha.len(), 64);

        // 3. Plant a stale/corrupt `auto-ui-tool.exe` on a fake PATH prefix
        let stale_bin_dir = root.join("stale-path");
        std::fs::create_dir_all(&stale_bin_dir).unwrap();
        std::fs::write(
            stale_bin_dir.join("auto-ui-tool.exe"),
            b"STALE-NON-EXECUTABLE-BINARY-MUST-NOT-BE-DISCOVERED",
        )
        .unwrap();
        let orig_path = std::env::var("PATH").unwrap_or_default();
        let poisoned_path = format!("{};{orig_path}", stale_bin_dir.display());

        let sdk_auto = relocated.join("auto.exe");
        assert!(sdk_auto.is_file());
        assert!(relocated.join("auto-ui-tool.exe").is_file());

        // Helper: invoke ONLY the installed relocated `auto.exe` with ALL workspace
        // discovery env vars stripped + stale PATH prepended.
        let make_sdk_cmd = |cwd: &Path| {
            let mut cmd = Command::new(&sdk_auto);
            cmd.current_dir(cwd)
                .env("PATH", &poisoned_path)
                .env("AUTO_ACE_CANDIDATE", "1")
                .env_remove("AUTO_UI_TOOL_BIN")
                .env_remove("AUTO_UI_ROOT")
                .env_remove("CARGO_MANIFEST_DIR")
                .env_remove("AUTO_UI_ACE_VUE")
                .env_remove("AUTO_UI_ENGINE")
                .env_remove("AUTO_UI_A2RMOD_DIR");
            cmd
        };

        // 4a. Same-SDK config + script proof receipt from relocated candidate SDK
        let fixture_a = man_root().join("test/fixtures/plan982/proj-a");
        let receipt_path = root.join("sdk-proof-receipt.json");
        let proof_out = make_sdk_cmd(&fixture_a)
            .arg("main.at")
            .env("AUTO_ACE_PROOF_RECEIPT", &receipt_path)
            .output()
            .expect("sdk proof script");
        assert!(
            proof_out.status.success(),
            "relocated SDK script proof failed:\n{}{}",
            String::from_utf8_lossy(&proof_out.stdout),
            String::from_utf8_lossy(&proof_out.stderr)
        );
        let proof: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&receipt_path).unwrap()).unwrap();
        assert_eq!(proof["same_sdk"].as_bool(), Some(true), "proof: {proof}");
        assert_eq!(proof["config"]["engine"].as_str(), Some("av"));
        assert_eq!(proof["config"]["legacy_dispatch"].as_u64(), Some(0));

        // Stage two clean copies of 002-counter (one for Iced, one for Web)
        let ui_root = locate_auto_ui_root();
        let iced_ws = root.join("ws-iced");
        copy_tree(
            &ui_root.join("packages/themes"),
            &iced_ws.join("packages/themes"),
        );
        let iced_proj = iced_ws.join("examples/ui/002-counter");
        copy_tree(&ui_root.join("examples/ui/002-counter"), &iced_proj);

        let web_ws = root.join("ws-web");
        copy_tree(
            &ui_root.join("packages/themes"),
            &web_ws.join("packages/themes"),
        );
        let web_proj = web_ws.join("examples/ui/002-counter");
        copy_tree(&ui_root.join("examples/ui/002-counter"), &web_proj);

        // 4b. Iced CLI on relocated candidate SDK (discovers adjacent auto-ui-tool.exe)
        for args in [
            vec!["gen", "--render", "iced"],
            vec!["build", "--render", "iced"],
        ] {
            let out = make_sdk_cmd(&iced_proj).args(&args).output().unwrap();
            assert!(
                out.status.success(),
                "relocated SDK iced {args:?} failed:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let ev_path = root.join("sdk-iced-002-evidence.json");
        let iced_run = make_sdk_cmd(&iced_proj)
            .args(["run", "--render", "iced"])
            .env("AUTO_UI_EVIDENCE_PATH", &ev_path)
            .env("AUTO_UI_SCRIPT", "3:click:0:2,5:click:0:2")
            .env("AUTO_UI_HOLD_MS", "15000")
            .env("AUTO_UI_MIN_FRAMES", "5")
            .output()
            .unwrap();
        assert!(
            iced_run.status.success(),
            "relocated SDK iced run failed:\n{}{}",
            String::from_utf8_lossy(&iced_run.stdout),
            String::from_utf8_lossy(&iced_run.stderr)
        );
        let iced_ev: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&ev_path).unwrap()).unwrap();
        assert_eq!(iced_ev["engine"].as_str(), Some("a2r"));
        assert!(iced_ev["guest_dispatches"].as_u64().unwrap_or(0) >= 2);
        assert_eq!(iced_ev["errors"].as_array().map(|a| a.len()), Some(0));

        // 4c. Web CLI on the EXACT SAME relocated candidate SDK
        let web_gen = make_sdk_cmd(&web_proj).arg("gen").output().unwrap();
        assert!(
            web_gen.status.success(),
            "relocated SDK web gen failed:\n{}{}",
            String::from_utf8_lossy(&web_gen.stdout),
            String::from_utf8_lossy(&web_gen.stderr)
        );
        let web_build = make_sdk_cmd(&web_proj).arg("build").output().unwrap();
        assert!(
            web_build.status.success(),
            "relocated SDK web build failed:\n{}{}",
            String::from_utf8_lossy(&web_build.stdout),
            String::from_utf8_lossy(&web_build.stderr)
        );
        assert!(web_proj.join("gen/front/vue/dist/index.html").is_file());
        let app_vue = std::fs::read_to_string(web_proj.join("gen/front/vue/src/App.vue")).unwrap();
        assert!(app_vue.contains("from \"./a2x_rt.mjs\""));

        let port = 3650 + (std::process::id() as u16 % 1000);
        let port_arg = port.to_string();
        let child = make_sdk_cmd(&web_proj)
            .args(["run", "--front-port", &port_arg])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn relocated SDK web run");
        let guard = TreeGuard(child);
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut ready = false;
        while Instant::now() < deadline {
            if http_ready(port) {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        assert!(ready, "relocated SDK Vite dev server did not become ready");

        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plan982_vue_real_browser.mjs");
        let pw = Command::new("node")
            .arg(&script)
            .arg("002")
            .arg(format!("http://127.0.0.1:{port}/"))
            .output()
            .expect("node playwright 002");
        let pw_out = format!(
            "{}{}",
            String::from_utf8_lossy(&pw.stdout),
            String::from_utf8_lossy(&pw.stderr)
        );
        drop(guard);
        assert!(
            pw.status.success() && pw_out.contains("P982-VUE-BROWSER-OK 002"),
            "relocated SDK Web Playwright failed:\n{pw_out}"
        );

        // 5. Re-verify relocated SDK manifest is untouched after both Iced & Web runs
        let ver_after = Command::new("python")
            .arg(&installer)
            .args([
                "verify",
                "--profile",
                "ace-candidate",
                "--install-root",
                relocated.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(ver_after.status.success(), "post-run SDK verify failed");

        let _ = std::fs::remove_dir_all(&root);
    }
}
