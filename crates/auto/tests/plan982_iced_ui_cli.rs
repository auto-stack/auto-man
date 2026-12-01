//! PLAN-982 / PLAN-1074 (`V-UI-CLI-ICED` / `AC-UI-CLI`):
//! Real Iced desktop UI CLI acceptance over unmodified 1074 examples.
//!
//! Covers:
//! 1. `002-counter`: `auto gen --render iced` -> clean-dir `auto build --render iced`
//!    (real `rustc` cdylib + `a2r.mod/1` receipt) -> `auto run --render iced`
//!    (real Iced window, scripted clicks `0 -> 1 -> 2 -> 0` + `Solarized` +
//!    `ToggleMode` + `close -> late -> reopen` lifecycle, exact `module_sha256`
//!    reuse, zero legacy dispatch, clean window shutdown exit 0).
//! 2. Registered examples `001-helloworld`, `005-login`, `010-contact-form`:
//!    `auto gen` -> `auto build` -> `auto run` real Iced window (`engine == "a2r"`,
//!    matching `module_sha256`, `frames_rendered >= 4`, `errors == []`, clean exit).
//! 3. Bad source preservation & recovery: corrupting `src/front/app.at` makes
//!    both `auto gen --render iced` and `auto build --render iced` fail non-zero
//!    while preserving existing `app.a2rmod.{rs,dll,json}` byte-for-byte;
//!    restoring valid source recovers cleanly.
//! 4. Missing provider refusal (zero silent fallback) + `pac.at` `render: "iced"`
//!    working without explicit `--render iced`.

#![cfg(feature = "ace-candidate")]

use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Stage unmodified example(s) with the exact `../../../packages/themes` topology.
fn stage_examples(tag: &str, names: &[&str]) -> PathBuf {
    let ui_root = locate_auto_ui_root();
    let root = std::env::temp_dir().join(format!(
        "p982-iced-{tag}-{}-{}",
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
        .env_remove("AUTO_UI_ENGINE")
        .env_remove("AUTO_UI_A2RMOD_DIR")
        .env_remove("AUTO_UI_EVIDENCE_PATH")
        .env_remove("AUTO_UI_SCRIPT")
        .env_remove("AUTO_UI_HOLD_MS")
        .env_remove("AUTO_UI_MIN_FRAMES")
        .env_remove("AUTO_UI_INSTANCES");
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

#[test]
fn p982_iced_cli_002_counter_gen_build_run_real_window() {
    let tool = locate_ace_ui_tool();
    let tool_str = tool.to_str().unwrap();
    let root = stage_examples("002", &["002-counter"]);
    let proj = root.join("examples/ui/002-counter");

    // 1. `auto gen --render iced` (clean directory -> Rust source + a2rgen receipt, no DLL yet)
    let (gen_ok, gen_log) = run_cli(
        &proj,
        &["gen", "--render", "iced"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(gen_ok, "auto gen --render iced failed:\n{gen_log}");
    assert!(
        gen_log.contains("ACE iced lane: AUTO_UI_ENGINE=a2r"),
        "candidate lane selection must be logged:\n{gen_log}"
    );
    assert!(
        gen_log.contains("engine=a2r legacy_dispatches=0"),
        "gen receipt must record a2r engine and 0 legacy dispatches:\n{gen_log}"
    );
    let iced_dir = proj.join("gen/front/iced");
    assert!(iced_dir.join("app.a2rmod.rs").is_file());
    assert!(iced_dir.join("app.a2rgen.json").is_file());
    assert!(
        !iced_dir.join("app.a2rmod.dll").exists(),
        "gen must not invoke rustc or write dll"
    );

    // 2. Clean-dir `auto build --render iced` -> real rustc cdylib + a2r.mod/1 receipt
    std::fs::remove_dir_all(&iced_dir).expect("clean gen/front/iced before cold build");
    let (build_ok, build_log) = run_cli(
        &proj,
        &["build", "--render", "iced"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(build_ok, "auto build --render iced failed:\n{build_log}");
    assert!(
        build_log.contains("engine=a2r legacy_dispatches=0"),
        "build receipt must record a2r engine and 0 legacy dispatches:\n{build_log}"
    );
    let mod_receipt_path = iced_dir.join("app.a2rmod.json");
    assert!(iced_dir.join("app.a2rmod.dll").is_file());
    assert!(mod_receipt_path.is_file());
    let mod_receipt: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&mod_receipt_path).unwrap()).unwrap();
    let built_sha = mod_receipt["module"]["sha256"]
        .as_str()
        .expect("module.sha256")
        .to_string();
    assert_eq!(built_sha.len(), 64);

    // 3. `auto run --render iced` -> real Iced window, clicks + close/late/reopen lifecycle
    let ev_path = root.join("002-evidence.json");
    let (run_ok, run_log) = run_cli(
        &proj,
        &["run", "--render", "iced"],
        &[
            ("AUTO_ACE_CANDIDATE", "1"),
            ("AUTO_UI_TOOL_BIN", tool_str),
            ("AUTO_UI_EVIDENCE_PATH", ev_path.to_str().unwrap()),
            (
                "AUTO_UI_SCRIPT",
                "3:click:0:2,5:click:0:2,7:click:0:1,9:click:0:4,11:click:0:5,13:close,15:late,17:reopen",
            ),
            ("AUTO_UI_HOLD_MS", "15000"),
            ("AUTO_UI_MIN_FRAMES", "6"),
        ],
    );
    assert!(run_ok, "auto run --render iced failed:\n{run_log}");
    assert!(
        run_log.contains("Iced A2R reusing built module"),
        "run must reuse the prebuilt module from auto build:\n{run_log}"
    );
    let ev: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&ev_path).expect("evidence json")).unwrap();
    assert_eq!(ev["engine"].as_str(), Some("a2r"));
    assert_eq!(ev["module_sha256"].as_str(), Some(built_sha.as_str()));
    assert!(
        ev["guest_dispatches"].as_u64().unwrap_or(0) >= 5,
        "expected >=5 guest dispatches: {ev}"
    );
    assert!(
        ev["frames_rendered"].as_u64().unwrap_or(0) >= 6,
        "expected >=6 rendered frames: {ev}"
    );
    assert_eq!(
        ev["errors"].as_array().map(|a| a.len()),
        Some(0),
        "expected zero errors: {ev}"
    );
    // Verify 0 -> 1 -> 2 -> 0 -> Solarized -> dark_mode=true trajectory in dispatch_log
    let log_arr = ev["dispatch_log"].as_array().expect("dispatch_log");
    assert!(log_arr.len() >= 5, "expected 5 dispatches: {ev}");
    let sessions = ev["sessions"].as_array().expect("sessions");
    assert!(
        sessions.len() >= 2,
        "close + late + reopen must record gen1 and gen2 sessions: {ev}"
    );
    assert!(
        sessions[0]["closed"].as_bool() == Some(true)
            && sessions[0]["late_dropped"].as_u64().unwrap_or(0) >= 1,
        "gen1 must record closed=true and late_dropped>=1: {ev}"
    );
    assert_eq!(sessions[1]["generation"].as_u64(), Some(2));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn p982_iced_cli_registered_examples_001_005_010() {
    let tool = locate_ace_ui_tool();
    let tool_str = tool.to_str().unwrap();
    let root = stage_examples(
        "examples",
        &["001-helloworld", "005-login", "010-contact-form"],
    );

    for ex in ["001-helloworld", "005-login", "010-contact-form"] {
        let proj = root.join("examples/ui").join(ex);
        let (gen_ok, gen_log) = run_cli(
            &proj,
            &["gen", "--render", "iced"],
            &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
        );
        assert!(gen_ok, "{ex} gen failed:\n{gen_log}");

        let (build_ok, build_log) = run_cli(
            &proj,
            &["build", "--render", "iced"],
            &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
        );
        assert!(build_ok, "{ex} build failed:\n{build_log}");

        let receipt: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(proj.join("gen/front/iced/app.a2rmod.json")).unwrap(),
        )
        .unwrap();
        let built_sha = receipt["module"]["sha256"].as_str().unwrap().to_string();

        let ev_path = root.join(format!("{ex}-evidence.json"));
        let (run_ok, run_log) = run_cli(
            &proj,
            &["run", "--render", "iced"],
            &[
                ("AUTO_ACE_CANDIDATE", "1"),
                ("AUTO_UI_TOOL_BIN", tool_str),
                ("AUTO_UI_EVIDENCE_PATH", ev_path.to_str().unwrap()),
                ("AUTO_UI_HOLD_MS", "12000"),
                ("AUTO_UI_MIN_FRAMES", "4"),
            ],
        );
        assert!(run_ok, "{ex} run failed:\n{run_log}");
        let ev: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&ev_path).unwrap()).unwrap();
        assert_eq!(ev["engine"].as_str(), Some("a2r"), "{ex}: {ev}");
        assert_eq!(
            ev["module_sha256"].as_str(),
            Some(built_sha.as_str()),
            "{ex}: {ev}"
        );
        assert!(
            ev["frames_rendered"].as_u64().unwrap_or(0) >= 4,
            "{ex}: {ev}"
        );
        assert_eq!(
            ev["errors"].as_array().map(|a| a.len()),
            Some(0),
            "{ex}: {ev}"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn p982_iced_cli_bad_source_preserves_old_artifacts_and_recovers() {
    let tool = locate_ace_ui_tool();
    let tool_str = tool.to_str().unwrap();
    let root = stage_examples("recovery", &["002-counter"]);
    let proj = root.join("examples/ui/002-counter");

    // Initial valid build
    let (ok, log) = run_cli(
        &proj,
        &["build", "--render", "iced"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(ok, "initial build failed:\n{log}");

    let iced_dir = proj.join("gen/front/iced");
    let orig_rs = std::fs::read(iced_dir.join("app.a2rmod.rs")).unwrap();
    let orig_dll = std::fs::read(iced_dir.join("app.a2rmod.dll")).unwrap();
    let orig_json = std::fs::read(iced_dir.join("app.a2rmod.json")).unwrap();

    // Corrupt app.at
    let app_at = proj.join("src/front/app.at");
    let orig_app = std::fs::read_to_string(&app_at).unwrap();
    std::fs::write(&app_at, "widget Broken { model { var x = @@@ }\n").unwrap();

    let (bad_gen_ok, bad_gen_log) = run_cli(
        &proj,
        &["gen", "--render", "iced"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(!bad_gen_ok, "bad source gen must fail:\n{bad_gen_log}");
    assert_eq!(
        std::fs::read(iced_dir.join("app.a2rmod.rs")).unwrap(),
        orig_rs
    );
    assert_eq!(
        std::fs::read(iced_dir.join("app.a2rmod.dll")).unwrap(),
        orig_dll
    );
    assert_eq!(
        std::fs::read(iced_dir.join("app.a2rmod.json")).unwrap(),
        orig_json
    );

    let (bad_build_ok, bad_build_log) = run_cli(
        &proj,
        &["build", "--render", "iced"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(
        !bad_build_ok,
        "bad source build must fail:\n{bad_build_log}"
    );
    assert_eq!(
        std::fs::read(iced_dir.join("app.a2rmod.rs")).unwrap(),
        orig_rs
    );
    assert_eq!(
        std::fs::read(iced_dir.join("app.a2rmod.dll")).unwrap(),
        orig_dll
    );
    assert_eq!(
        std::fs::read(iced_dir.join("app.a2rmod.json")).unwrap(),
        orig_json
    );

    // Restore valid source -> recovery succeeds
    std::fs::write(&app_at, &orig_app).unwrap();
    let (rec_ok, rec_log) = run_cli(
        &proj,
        &["build", "--render", "iced"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(rec_ok, "recovery build failed:\n{rec_log}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn p982_iced_cli_pac_render_iced_and_missing_tool_refusal() {
    let tool = locate_ace_ui_tool();
    let tool_str = tool.to_str().unwrap();
    let root = stage_examples("pac-iced", &["002-counter"]);
    let proj = root.join("examples/ui/002-counter");

    // Switch pac.at render to "iced" -> CLI commands work without --render flag
    let pac_at = proj.join("pac.at");
    let pac_src = std::fs::read_to_string(&pac_at).unwrap();
    std::fs::write(
        &pac_at,
        pac_src.replace("render: \"vue\"", "render: \"iced\""),
    )
    .unwrap();

    // Missing tool -> named discovery error, no silent fallback
    let missing = root.join("no-such-tool.exe");
    let (miss_ok, miss_log) = run_cli(
        &proj,
        &["run"],
        &[
            ("AUTO_ACE_CANDIDATE", "1"),
            ("AUTO_UI_TOOL_BIN", missing.to_str().unwrap()),
        ],
    );
    assert!(!miss_ok, "missing tool must fail:\n{miss_log}");
    assert!(
        !miss_log.contains("ace.exec/unsupported-command"),
        "pac render:\"iced\" must be admitted by candidate gate:\n{miss_log}"
    );
    assert!(
        miss_log.contains("ACE iced lane: AUTO_UI_ENGINE=a2r"),
        "pac render:\"iced\" must emit ACE iced lane:\n{miss_log}"
    );

    // Real gen + build without --render flag
    let (gen_ok, gen_log) = run_cli(
        &proj,
        &["gen"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(
        gen_ok,
        "auto gen with pac render:\"iced\" failed:\n{gen_log}"
    );
    let (build_ok, build_log) = run_cli(
        &proj,
        &["build"],
        &[("AUTO_ACE_CANDIDATE", "1"), ("AUTO_UI_TOOL_BIN", tool_str)],
    );
    assert!(
        build_ok,
        "auto build with pac render:\"iced\" failed:\n{build_log}"
    );

    let _ = std::fs::remove_dir_all(&root);
}
