//! PLAN-1330: real command-line project script I/O and import closure.

#![cfg(all(windows, feature = "ace-candidate"))]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(root: &Path, sys: bool, args: &[&str], stdin: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_auto"));
    command
        .current_dir(root)
        .arg("main.at")
        .args(args)
        .env("AUTO_ACE_CANDIDATE", "1")
        .env("AUTO_ACE_SCRIPT_SYS", if sys { "1" } else { "0" })
        .env("ACE_P1330_TEST_VALUE", "发布")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("start auto");
    if let Some(text) = stdin {
        child
            .stdin
            .take()
            .expect("pipe")
            .write_all(text.as_bytes())
            .unwrap();
    }
    child.wait_with_output().expect("run auto")
}

#[test]
fn p1330_project_script_stdout_is_json_on_both_cli_routes() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.at"),
        r#"use env: get
use lib: answer
fn main() int {
    let value = get("ACE_P1330_TEST_VALUE")
    if answer() == 42 {
        print("{\"value\":\"" + value + "\"}")
        eprint("diagnostic")
    }
    return 0
}
"#,
    )
    .unwrap();
    fs::write(
        root.path().join("lib.at"),
        "use deep: item\npub fn answer() int { return item() }",
    )
    .unwrap();
    fs::write(
        root.path().join("deep.at"),
        "pub fn item() int { return 42 }",
    )
    .unwrap();
    fs::write(
        root.path().join("probe.at"),
        "use file: write_text\ninvalid unrelated source",
    )
    .unwrap();
    fs::write(root.path().join("old-probe.at"), "invalid unrelated source").unwrap();
    for sys in [false, true] {
        let output = run(root.path(), sys, &[], None);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("stdout is a JSON document");
        assert_eq!(value, serde_json::json!({ "value": "发布" }));
        assert_eq!(output.stderr, b"diagnostic\n");
    }
}

#[test]
fn p1330_project_script_missing_module_has_original_unit() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.at"),
        "use lib: run\nfn main() int { return run() }",
    )
    .unwrap();
    fs::write(
        root.path().join("lib.at"),
        "use missing: answer\npub fn run() int { return answer() }",
    )
    .unwrap();
    let output = run(root.path(), true, &[], None);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        stderr.contains("source.module-missing")
            && stderr.contains("app::lib")
            && stderr.contains("missing"),
        "{stderr}"
    );
}

#[test]
fn p1330_project_script_preserves_sys_stdin_and_argv() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.at"),
        r#"use helper: suffix
use std.process.args
fn main(input str) int {
    if args().len() == 3 {
        print(input + suffix())
    }
    return 0
}
"#,
    )
    .unwrap();
    fs::write(
        root.path().join("helper.at"),
        "pub fn suffix() Str { return \"-ok\" }",
    )
    .unwrap();
    let output = run(root.path(), true, &["alpha", "beta"], Some("input"));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"input-ok\n");
}

#[test]
fn p1334_project_script_reports_all_diagnostics_with_function_names() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.at"),
        concat!(
            "use lib: patch_items\n",
            "fn main() int {\n",
            "    return patch_items()\n",
            "}\n",
        ),
    )
    .unwrap();
    fs::write(
        root.path().join("lib.at"),
        concat!(
            "pub type Item {\n",
            "    name str\n",
            "}\n",
            "pub fn patch_items() int {\n",
            "    var xs = [Item(\"a\")]\n",
            "    let a = Item(\"b\")\n",
            "    xs[0] = a\n",
            "    var ys []Item = []\n",
            "    let b = Item(\"c\")\n",
            "    ys.push(b)\n",
            "    return 0\n",
            "}\n",
        ),
    )
    .unwrap();
    let output = run(root.path(), true, &[], None);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let normalized = stderr
        .replace("\r\n", "\n")
        .replace("\n  │ ", " ");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(
        normalized.contains("app::lib: [fn patch_items] storing an owned element")
            && normalized.contains("app::lib: [fn patch_items] pushing an owned element"),
        "expected both diagnostics with function name in stderr, got:\n{stderr}"
    );
}
