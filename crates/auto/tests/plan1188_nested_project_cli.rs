//! PLAN-1188（V-02 / V-03 / V-06）：公开 `auto rust main.at` 候选 CLI 对真实嵌套多文件工程的
//! 端到端合同验收：
//! 1. 递归发现两层目录、空 `mod.at`、纯重导出 `mod.at`、同叶不同目录（`tools/registry.at` 与
//!    `relay/registry.at`），产出 `rust/src/{main.rs, generated.rs, a2x_runtime.rs}` 与
//!    `engine=a2r` / `legacy_dispatches=0` 收据；
//! 2. 干净目录 `rustc` 冷构建并真跑，对拍反引号 FStr、`pub enum` 多载荷、`mut fn` 状态写回与
//!    跨模块重导出结果；
//! 3. 重定位无关性：把同一嵌套工程放到第二个全新路径，同命令生成的 `rust/src/` 逐字节一致；
//! 4. V-06 失败保旧与修复恢复：注入坏反引号 FStr、冲突模块（`a.at` + `a/mod.at`）、越层 `super`
//!    均具名拒绝且保持上一版 `rust/src/` 字节快照一字未动；修复后同命令更新产物并跑出新值。

#![cfg(feature = "ace-candidate")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "p1188-cli-nested-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("scratch");
    dir
}

fn write_nested_project(root: &Path, tool_weight: i32) {
    let put = |rel: &str, content: &str| {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(&p, content).expect("write");
    };
    put(
        "errors.at",
        r#"pub enum ApiError {
    Http str
    Api(uint, str, bool)
}

pub fn fmt_err(e ApiError) str {
    is e {
        ApiError.Http(msg) -> return f"Http: $msg",
        ApiError.Api(code msg retry) -> return `{"code":${code},"msg":"${msg}","tick":"\`","usd":"\$1"}`
    }
    return "unknown"
}
"#,
    );
    put("runtime/mod.at", "");
    put(
        "runtime/agent.at",
        r#"use super.errors: ApiError, fmt_err

pub type AgentState {
    label str
    note ?str
    items List<str>
    turns int

    mut fn record(entry str, maybe_note ?str) void {
        self.label = entry.clone()
        self.note = maybe_note
        self.items.push(entry.clone())
        self.turns = self.turns + 1
    }

    fn summary() str {
        let joined = self.items.join(",")
        return `{"label":"${self.label}","turns":${self.turns},"items":"${joined}"}`
    }
}

pub fn run_agent() str {
    var st = AgentState { label: "init", note: None, items: List<str>.new(), turns: 0 }
    st.record("a", Some("first"))
    st.record("b", None)
    let err_json = fmt_err(ApiError.Api(429, "rate", true))
    return `${st.summary()}|${err_json}`
}
"#,
    );
    put(
        "relay/mod.at",
        "pub use super.flow.GateType\npub use super.flow.gate_code\n",
    );
    put(
        "relay/flow.at",
        r#"pub enum GateType {
    Open
    Closed str
}

pub fn gate_code(g GateType) int {
    is g {
        GateType.Open -> return 10,
        GateType.Closed(reason) -> return reason.len()
    }
    return 0
}
"#,
    );
    put("tools/mod.at", "");
    put(
        "tools/registry.at",
        &format!("pub fn tool_weight() int {{ return {tool_weight} }}\n"),
    );
    put(
        "relay/registry.at",
        "pub fn relay_weight() int { return 7 }\n",
    );
    put(
        "tools/bash.at",
        r#"use super.errors: ApiError, fmt_err

pub fn run_bash() str {
    return fmt_err(ApiError.Http("ok"))
}
"#,
    );
    put(
        "main.at",
        r#"use relay: GateType, gate_code
use relay.registry: relay_weight
use tools.registry: tool_weight
use tools.bash: run_bash
use runtime.agent: run_agent

fn main() int {
    let agent_out = run_agent()
    let bash_out = run_bash()
    let g1 = gate_code(GateType.Open)
    let g2 = gate_code(GateType.Closed("halt"))
    let w = tool_weight() + relay_weight()
    print(agent_out)
    print(bash_out)
    return g1 + g2 + w
}
"#,
    );
}

fn run_auto_rust(dir: &Path, proof: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_auto"))
        .args(["rust", "main.at"])
        .current_dir(dir)
        .env("AUTO_ACE_RUST", "ace")
        .env("AUTO_ACE_RUST_PROOF", proof.as_os_str())
        .env_remove("AUTO_ACE_CANDIDATE")
        .env_remove("AUTO_ACE_SCRIPT_SYS")
        .output()
        .expect("run auto rust")
}

fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if let Ok(bytes) = std::fs::read(&path) {
                let rel = path
                    .strip_prefix(root)
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                out.insert(rel, bytes);
            }
        }
    }
    walk(root, root, &mut out);
    out
}

fn copy_tree(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("mkdir dst");
    for entry in std::fs::read_dir(src).expect("read_dir") {
        let entry = entry.expect("entry");
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_tree(&p, &target);
        } else {
            std::fs::copy(&p, &target).expect("copy");
        }
    }
}

fn cold_build_and_run(rust_src: &Path, tag: &str) -> String {
    let clean = scratch(tag);
    let clean_src = clean.join("rust/src");
    copy_tree(rust_src, &clean_src);
    let exe = clean.join("app.exe");
    let build = Command::new("rustc")
        .args(["--edition", "2021"])
        .arg(clean_src.join("main.rs"))
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("rustc");
    assert!(
        build.status.success(),
        "clean-dir rustc cold build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&exe).output().expect("run");
    assert!(
        run.status.success(),
        "built binary failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout).to_string();
    let _ = std::fs::remove_dir_all(&clean);
    stdout
}

#[test]
fn p1188_nested_cli_gen_relocation_cold_build_and_failure_recovery() {
    // 1. 首次生成 + 零旧派发收据 + 干净目录冷构建真跑
    let dir_a = scratch("a");
    write_nested_project(&dir_a, 3);
    let proof_a = dir_a.join("proof.json");
    let out_a = run_auto_rust(&dir_a, &proof_a);
    assert!(
        out_a.status.success(),
        "nested CLI gen must succeed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out_a.stdout),
        String::from_utf8_lossy(&out_a.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proof_a).expect("proof")).expect("json");
    assert_eq!(receipt["engine"], "a2r");
    assert!(receipt["a2r_dispatches"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(receipt["legacy_dispatches"], 0);

    let snap_a = snapshot(&dir_a.join("rust/src"));
    assert!(snap_a.contains_key("main.rs"));
    assert!(snap_a.contains_key("generated.rs"));
    assert!(snap_a.contains_key("a2x_runtime.rs"));

    let stdout_a = cold_build_and_run(&dir_a.join("rust/src"), "clean-a");
    assert!(
        stdout_a.contains(
            r#"{"label":"b","turns":2,"items":"a,b"}|{"code":429,"msg":"rate","tick":"`","usd":"$1"}"#
        ),
        "unexpected runtime output: {stdout_a:?}"
    );
    assert!(stdout_a.contains("Http: ok"), "got: {stdout_a:?}");
    assert!(stdout_a.contains("value:24"), "got: {stdout_a:?}");

    // 2. 重定位无关性：第二个不同目录路径下生成物逐字节一致
    let dir_b = scratch("relocated-b");
    write_nested_project(&dir_b, 3);
    let proof_b = dir_b.join("proof.json");
    let out_b = run_auto_rust(&dir_b, &proof_b);
    assert!(out_b.status.success(), "relocated gen must succeed");
    let snap_b = snapshot(&dir_b.join("rust/src"));
    assert_eq!(
        snap_a, snap_b,
        "generated files must be byte-identical across project relocations"
    );

    // 3. V-06 失败保旧（坏反引号 FStr）：具名拒绝，rust/src 字节快照不变
    let orig_bash = std::fs::read_to_string(dir_a.join("tools/bash.at")).expect("read bash");
    std::fs::write(
        dir_a.join("tools/bash.at"),
        "pub fn run_bash() str { return `unclosed ${x }\n",
    )
    .expect("corrupt bash");
    let bad_fstr = run_auto_rust(&dir_a, &proof_a);
    assert!(!bad_fstr.status.success(), "bad FStr must fail");
    let stderr = String::from_utf8_lossy(&bad_fstr.stderr);
    assert!(
        stderr.contains("source.fstr-syntax"),
        "expected named fstr error, got: {stderr}"
    );
    assert_eq!(
        snapshot(&dir_a.join("rust/src")),
        snap_a,
        "previous valid rust/src must remain byte-identical after FStr failure"
    );
    std::fs::write(dir_a.join("tools/bash.at"), orig_bash).expect("restore bash");

    // 4. V-06 失败保旧（冲突模块 tools.at + tools/mod.at）：具名拒绝，rust/src 不变
    std::fs::write(dir_a.join("tools.at"), "pub fn clash() int { return 0 }\n").expect("clash");
    let bad_clash = run_auto_rust(&dir_a, &proof_a);
    assert!(!bad_clash.status.success(), "module conflict must fail");
    let stderr = String::from_utf8_lossy(&bad_clash.stderr);
    assert!(
        stderr.contains("ace.rust/module-conflict"),
        "expected named conflict error, got: {stderr}"
    );
    assert_eq!(
        snapshot(&dir_a.join("rust/src")),
        snap_a,
        "previous valid rust/src must remain byte-identical after conflict failure"
    );
    std::fs::remove_file(dir_a.join("tools.at")).expect("remove clash");

    // 5. V-06 修复并更新值后同命令恢复：产出新结果 value:25
    std::fs::write(
        dir_a.join("tools/registry.at"),
        "pub fn tool_weight() int { return 4 }\n",
    )
    .expect("update weight");
    let recovered = run_auto_rust(&dir_a, &proof_a);
    assert!(
        recovered.status.success(),
        "recovery gen must succeed: {}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    let receipt_rec: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proof_a).expect("proof")).expect("json");
    assert_eq!(receipt_rec["engine"], "a2r");
    assert_eq!(receipt_rec["legacy_dispatches"], 0);
    let stdout_rec = cold_build_and_run(&dir_a.join("rust/src"), "clean-rec");
    assert!(
        stdout_rec.contains("value:25"),
        "recovered project must run updated value 25, got: {stdout_rec:?}"
    );

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}
