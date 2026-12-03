//! PLAN-1194（V-01）：公开 `AUTO_ACE_RUST=ace auto rust main.at` 与 `auto build`（`pac.at`）
//! 对两级模块工程按需装配 stdlib（`std.httpclient` / `std.file` / `std.fs` / `std.path` /
//! `std.digest` / `std.bytes` / `std.env`），干净目录 `rustc` 冷构建运行，并核对：
//! 1. `engine=a2r`, `legacy_dispatches=0` 收据；
//! 2. 明文回环 HTTP POST 头/体/状态；
//! 3. 本地文件堆路径/walk/内容 + 已知字节 SHA-256 与 Base64；
//! 4. 负控：坏源保旧（`rust/src` 逐字节不动）、仅文件工程不含 `a2x_net_`、缺失导入拒。

#![cfg(feature = "ace-candidate")]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "p1194-cli-{}-{}-{}",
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

fn auto_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_auto"))
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).expect("read_dir") {
        let e = e.expect("entry");
        let p = e.path();
        if p.is_file() {
            out.insert(
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).expect("read"),
            );
        }
    }
    out
}

fn run_auto(dir: &Path, args: &[&str], proof: &Path) -> std::process::Output {
    Command::new(auto_bin())
        .current_dir(dir)
        .args(args)
        .env("AUTO_ACE_RUST", "ace")
        .env("AUTO_ACE_RUST_PROOF", proof)
        .output()
        .expect("run auto")
}

#[test]
fn p1194_v01_cli_auto_rust_stdlib_and_preserve() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req_bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).expect("read req");
            if n == 0 {
                break;
            }
            req_bytes.extend_from_slice(&buf[..n]);
            let s = String::from_utf8_lossy(&req_bytes);
            if let Some(hdr_end) = s.find("\r\n\r\n") {
                if s[hdr_end + 4..].len() >= 7 {
                    break;
                }
            }
        }
        let req = String::from_utf8_lossy(&req_bytes).to_string();
        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\np1194";
        stream.write_all(resp.as_bytes()).expect("write resp");
        stream.flush().ok();
        req
    });

    // 1. Two-level project via `auto rust main.at`
    let dir = scratch("rust-cmd");
    std::fs::create_dir_all(dir.join("tools")).expect("mkdir tools");
    std::fs::write(dir.join("tools/mod.at"), "").expect("write tools/mod.at");
    std::fs::write(
        dir.join("tools/probe.at"),
        r#"use std.file.write_text
use std.file.read_text
use std.path.join
use std.fs.fs_walk
use std.fs.fs_walk_count
use std.digest.sha256_hex
use std.bytes.to_base64
use std.httpclient.http_request
use std.httpclient.http_req_header
use std.httpclient.http_req_body_text
use std.httpclient.http_send
use std.httpclient.http_body_read_text
use std.httpclient.http_body_close

pub fn run_all(root Str, url Str) Str {
    let f = join(root.clone(), "data.txt")
    write_text(f.clone(), "abc")
    let content = read_text(f)
    let walk = fs_walk(root, 4, 32)
    let cnt = fs_walk_count(walk)
    let h = sha256_hex(content.clone())
    let b64 = to_base64(content)

    let r0 = http_request("POST", url)
    let r1 = http_req_header(r0, "X-Client", "auto-cli")
    let r2 = http_req_body_text(r1, "{\"v\":1}")
    let resp = http_send(r2)
    let body = http_body_read_text(resp.body_handle, 4096)
    http_body_close(resp.body_handle)
    return `${cnt}|${h}|${b64}|${resp.status}|${body.text}`
}
"#,
    )
    .expect("write probe.at");
    std::fs::write(
        dir.join("main.at"),
        format!(
            r#"use tools.probe.run_all
use std.env.get

fn main() int {{
    let root = get("P1194_CLI_DIR")
    let out = run_all(root, "http://127.0.0.1:{port}/v01")
    print(out)
    return 0
}}
"#
        ),
    )
    .expect("write main.at");

    let proof = dir.join("proof.json");
    let out = run_auto(&dir, &["rust", "main.at"], &proof);
    assert!(
        out.status.success(),
        "auto rust failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proof).expect("proof")).expect("json");
    assert_eq!(receipt["engine"], "a2r");
    assert!(receipt["a2r_dispatches"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(receipt["legacy_dispatches"], 0);

    let snap_ok = snapshot(&dir.join("rust/src"));
    let exe = dir.join("v01.exe");
    let build = Command::new("rustc")
        .args(["--edition", "2021"])
        .arg(dir.join("rust/src/main.rs"))
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("rustc");
    assert!(
        build.status.success(),
        "rustc failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let probe_fs = dir.join("fs_root");
    std::fs::create_dir_all(&probe_fs).expect("mkdir fs_root");
    let run = Command::new(&exe)
        .env("P1194_CLI_DIR", &probe_fs)
        .output()
        .expect("run");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains(
            "1|ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad|YWJj|200|p1194"
        ),
        "unexpected stdout: {stdout:?}"
    );
    let req = server.join().expect("server");
    assert!(req.starts_with("POST /v01 HTTP/1.1"), "{req:?}");
    assert!(req.to_ascii_lowercase().contains("x-client: auto-cli"), "{req:?}");
    assert!(req.contains("{\"v\":1}"), "{req:?}");

    // 2. Bad source preserves previous valid rust/src byte-for-byte
    std::fs::write(
        dir.join("main.at"),
        "use std.nonexistent.bad\nfn main() int { return bad() }\n",
    )
    .expect("write bad main.at");
    let proof_err = dir.join("proof_err.json");
    let out_err = run_auto(&dir, &["rust", "main.at"], &proof_err);
    assert!(!out_err.status.success(), "missing std import must fail");
    assert_eq!(snapshot(&dir.join("rust/src")), snap_ok, "must preserve old rust/src");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p1194_v01_cli_auto_build_file_only_zero_net() {
    // 3. `auto build` with `pac.at` on a file-only project (no network imports)
    let dir_build = scratch("build-cmd");
    std::fs::write(
        dir_build.join("pac.at"),
        "name: \"p1194-file\"\nlang: \"rust\"\nbackend: \"rust\"\napp(\"p1194-file\") { recurse: true }\n",
    )
    .expect("write pac.at");
    std::fs::write(
        dir_build.join("main.at"),
        r#"use std.file.exists
fn main() int {
    if exists(".") { print("ok-file") }
    return 0
}
"#,
    )
    .expect("write main.at");
    let proof_build = dir_build.join("proof_build.json");
    let out_build = run_auto(&dir_build, &["build"], &proof_build);
    assert!(
        out_build.status.success(),
        "auto build failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out_build.stdout),
        String::from_utf8_lossy(&out_build.stderr)
    );
    let receipt_build: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proof_build).expect("proof_build"))
            .expect("json");
    assert_eq!(receipt_build["engine"], "a2r");
    assert_eq!(receipt_build["legacy_dispatches"], 0);
    let gen_rs = std::fs::read_to_string(dir_build.join("rust/src/generated.rs")).expect("gen.rs");
    assert!(
        !gen_rs.contains("a2x_net_"),
        "file-only auto build must not emit a2x_net_ calls"
    );
    let built_exe = dir_build.join("rust/target/debug/p1194-file.exe");
    let run_file = Command::new(&built_exe).output().expect("run file-only");
    assert!(run_file.status.success());
    assert!(String::from_utf8_lossy(&run_file.stdout).contains("ok-file"));

    let _ = std::fs::remove_dir_all(&dir_build);
}

#[test]
fn p1194_v02_cli_shared_map_str_str() {
    let dir = scratch("v02-map");
    std::fs::write(
        dir.join("pac.at"),
        "name: \"p1194-v02\"\nlang: \"rust\"\nbackend: \"rust\"\napp(\"p1194-v02\") { recurse: true }\n",
    )
    .expect("write pac.at");
    std::fs::create_dir_all(dir.join("tools")).expect("mkdir tools");
    std::fs::write(
        dir.join("settings.at"),
        r#"pub type Settings {
    vars Map<str, str>

    static fn empty() Settings {
        return Settings { vars: Map.new() }
    }
}

pub fn build_settings() Settings {
    var s = Settings.empty()
    s.vars.insert("API_KEY", "k1")
    s.vars.insert("BASE_URL", "http://localhost")
    s.vars.set("API_KEY", "k2")
    return s
}
"#,
    )
    .expect("write settings.at");
    std::fs::write(
        dir.join("tools/registry.at"),
        r#"pub type ToolRegistry {
    defs Map<str, str>

    static fn new() ToolRegistry {
        return ToolRegistry { defs: Map.new() }
    }

    mut fn register(name str, def str) void {
        self.defs.set(name, def)
    }

    fn get_or_empty(name str) Str {
        return self.defs.get_or(name, "")
    }
}
"#,
    )
    .expect("write registry.at");
    std::fs::write(
        dir.join("main.at"),
        r#"use settings.build_settings
use tools.registry.ToolRegistry

fn main() int {
    let s = build_settings()
    var r = ToolRegistry.new()
    r.register("Bash", "run")
    r.register("Read", "cat")
    let removed = r.defs.remove("Read")
    let rm_i = if removed { 1 } else { 0 }
    print(`${s.vars.get_or("API_KEY", "none")}|${r.get_or_empty("Bash")}|${rm_i}|${r.defs.len()}`)
    return 0
}
"#,
    )
    .expect("write main.at");

    let proof = dir.join("proof.json");
    let out = run_auto(&dir, &["build"], &proof);
    assert!(
        out.status.success(),
        "auto build failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proof).expect("proof")).expect("json");
    assert_eq!(receipt["engine"], "a2r");
    assert_eq!(receipt["legacy_dispatches"], 0);

    let exe = dir.join("rust/target/debug/p1194-v02.exe");
    let run = Command::new(&exe).output().expect("run v02");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("k2|run|1|1"), "unexpected stdout: {stdout:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p1194_v03_cli_json_and_fs_compat() {
    let dir = scratch("v03-json-fs");
    let probe = dir.join("probe");
    std::fs::create_dir_all(&probe).expect("mkdir probe");
    std::fs::write(probe.join("a.txt"), b"plain text\n").expect("write a.txt");
    std::fs::write(probe.join("b.bin"), b"\x7fELF\x00\x02").expect("write b.bin");
    std::fs::write(
        dir.join("pac.at"),
        "name: \"p1194-v03\"\nlang: \"rust\"\nbackend: \"rust\"\napp(\"p1194-v03\") { recurse: true }\n",
    )
    .expect("write pac.at");
    std::fs::write(
        dir.join("main.at"),
        r#"use std.json
use std.fs.mkdir_all
use std.fs.list_dir
use std.fs.is_binary
use std.env.get as env_get

fn main() int {
    let root = env_get("P1194_V03_CLI_DIR")
    let mk = mkdir_all(root.clone() + "/nested/dir")
    let names = list_dir(root.clone())
    var t_bin = 0
    if is_binary(root.clone() + "/a.txt") { t_bin = 1 }
    var b_bin = 0
    if is_binary(root + "/b.bin") { b_bin = 1 }
    let j = json.parse("{\"id\":5000000000,\"tag\":\"ok\"}")
    var out = ""
    is j {
        Some(v) -> {
            let id = v.get_i64("id")
            let label = v.get_str("tag")
            let s = v.to_string()
            out = `${id}|${label}|${s.len()}`
        }
        None -> { out = "err" }
    }
    print(`${mk}|${names.len()}|${t_bin}|${b_bin}|${out}`)
    return 0
}
"#,
    )
    .expect("write main.at");

    let proof = dir.join("proof.json");
    let out = run_auto(&dir, &["build"], &proof);
    assert!(
        out.status.success(),
        "auto build failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proof).expect("proof")).expect("json");
    assert_eq!(receipt["engine"], "a2r");
    assert_eq!(receipt["legacy_dispatches"], 0);

    let exe = dir.join("rust/target/debug/p1194-v03.exe");
    let run = Command::new(&exe)
        .env("P1194_V03_CLI_DIR", &probe)
        .output()
        .expect("run v03");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("0|3|0|1|5000000000|ok|"),
        "unexpected stdout: {stdout:?}"
    );
    assert!(probe.join("nested/dir").is_dir());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn p1194_v04_cli_extended_map_shapes() {
    let dir = scratch("v04-coder-data");
    std::fs::write(
        dir.join("pac.at"),
        "name: \"p1194-v04\"\nlang: \"rust\"\nbackend: \"rust\"\napp(\"p1194-v04\") { recurse: true }\n",
    )
    .expect("write pac.at");
    std::fs::write(
        dir.join("schema.at"),
        r#"pub type ToolMeta {
    desc Str
    cost u32
}

pub fn maybe_env(ok bool) ?Map<str, str> {
    if !ok {
        return None
    }
    var m Map<str, str> = Map.new()
    m.set("MODE", "fast")
    return Some(m)
}
"#,
    )
    .expect("write schema.at");
    std::fs::write(
        dir.join("main.at"),
        r#"use schema.ToolMeta
use schema.maybe_env

fn main() int {
    var meta_map Map<str, ToolMeta> = Map.new()
    meta_map.set("bash", ToolMeta { desc: "exec", cost: 5u32 })
    var bash_out = ""
    let got_bash = meta_map.get("bash")
    is got_bash {
        Some(tm) -> { bash_out = `${tm.desc}:${tm.cost}` }
        None -> { bash_out = "none" }
    }

    var tags_map Map<str, List<str>> = Map.new()
    var ts List<Str> = List.new()
    ts.push("a")
    ts.push("b")
    tags_map.set("k1", ts.move)
    var tag_len = 0
    let got_tags = tags_map.get("k1")
    is got_tags {
        Some(xs) -> { tag_len = xs.len() }
        None -> {}
    }

    var counts Map<str, u32> = Map.new()
    counts.set("hits", 42u32)
    let c_hits = counts.get_or("hits", 0u32)

    var flags Map<str, bool> = Map.new()
    flags.set("enabled", true)
    var f_i = 0
    if flags.get_or("enabled", false) { f_i = 1 }

    var env_val = ""
    let opt_m = maybe_env(true)
    is opt_m {
        Some(em) -> { env_val = em.get_or("MODE", "none") }
        None -> {}
    }

    counts.clear()
    print(`${bash_out}|${tag_len}|${c_hits}|${counts.len()}|${f_i}|${env_val}`)
    return 0
}
"#,
    )
    .expect("write main.at");

    let proof = dir.join("proof.json");
    let out = run_auto(&dir, &["build"], &proof);
    assert!(
        out.status.success(),
        "auto build failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&proof).expect("proof")).expect("json");
    assert_eq!(receipt["engine"], "a2r");
    assert_eq!(receipt["legacy_dispatches"], 0);

    let exe = dir.join("rust/target/debug/p1194-v04.exe");
    let run = Command::new(&exe).output().expect("run v04");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("exec:5|2|42|0|1|fast"),
        "unexpected stdout: {stdout:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
