//! PLAN-1195 T-04 (V-04) & T-05 (CLI leg):
//! - V-04: Public CLI `AUTO_ACE_RUST=ace auto rust main.at` with `std.httpclient`,
//!   `std.process.shell_exec`, `std.io.read_line`, `std.env`, and `std.time`.
//! - V-05: Public CLI `AUTO_ACE_RUST=ace auto build` (`pac.at`) with `std.httpserver`
//!   and `std.process.shell_capture`.

#![cfg(feature = "ace-candidate")]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "p1195-cli-{}-{}-{}",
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

fn run_auto(dir: &Path, args: &[&str], proof: &Path) -> std::process::Output {
    Command::new(auto_bin())
        .current_dir(dir)
        .args(args)
        .env("AUTO_ACE_RUST", "ace")
        .env("AUTO_ACE_RUST_PROOF", proof)
        .output()
        .expect("run auto")
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() {
                out.insert(
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                    std::fs::read(&p).expect("read"),
                );
            }
        }
    }
    out
}

#[test]
fn p1195_v04_cli_auto_rust_controlled_host() {
    let t0 = Instant::now();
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
                if s[hdr_end + 4..].len() >= 5 {
                    break;
                }
            }
        }
        let req = String::from_utf8_lossy(&req_bytes).to_string();
        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nv04!";
        stream.write_all(resp.as_bytes()).expect("write resp");
        stream.flush().ok();
        req
    });

    let dir = scratch("v04-rust");
    std::fs::create_dir_all(dir.join("agent")).expect("mkdir agent");
    std::fs::write(dir.join("agent/mod.at"), "").expect("write agent/mod.at");
    std::fs::write(
        dir.join("agent/host.at"),
        format!(
            r#"use std.httpclient.http_post_bearer
use std.process.shell_exec
use std.io.read_line
use std.env.set as env_set
use std.env.get as env_get
use std.time.now_ms
use std.time.sleep_ms
use std.text.contains as str_contains

pub fn run_probe() int {{
    let _e = env_set("AUTO_P1195_V04", "ok1195")
    if (env_get("AUTO_P1195_V04") != "ok1195") {{ return 1 }}
    let t0 = now_ms()
    let _sl = sleep_ms(1)
    if (now_ms() < t0) {{ return 2 }}

    let line = read_line()
    if (!str_contains(line, "stdin_v04")) {{ return 3 }}

    let sh = shell_exec("echo v04_cmd", 5000)
    if (!str_contains(sh, "v04_cmd")) {{ return 4 }}

    let resp = http_post_bearer("http://127.0.0.1:{port}/chat", "hello", "tok-v04", "")
    if (!resp.ok || resp.status != 200 || resp.body != "v04!") {{ return 5 }}
    return 0
}}
"#
        ),
    )
    .expect("write agent/host.at");
    std::fs::write(
        dir.join("main.at"),
        "use agent.host.run_probe\n\nfn main() int {\n    return run_probe()\n}\n",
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
    assert_eq!(receipt["legacy_dispatches"], 0);

    let rust_src = dir.join("rust/src");
    let exe = dir.join("v04.exe");
    let rustc = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--edition", "2021"])
        .arg(rust_src.join("main.rs"))
        .args(["-l", "advapi32", "-l", "ws2_32", "-o"])
        .arg(&exe)
        .current_dir(&dir)
        .output()
        .expect("rustc");
    assert!(
        rustc.status.success(),
        "rustc failed:\n{}",
        String::from_utf8_lossy(&rustc.stderr)
    );

    let mut child = Command::new(&exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(&dir)
        .spawn()
        .expect("spawn v04");
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"stdin_v04\n").unwrap();
    }
    let run = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout).trim().to_string();
    assert!(run.status.success(), "exe failed: {stdout}");
    assert_eq!(stdout, "value:0", "unexpected stdout: {stdout}");

    let req = server.join().expect("server");
    assert!(req.contains("POST /chat HTTP/1.1"), "req={req:?}");
    assert!(req.contains("Bearer tok-v04"), "req={req:?}");

    let _ = std::fs::remove_dir_all(&dir);
    let elapsed = t0.elapsed().as_secs_f64();
    eprintln!("[plan1195_cli] p1195_v04_cli_auto_rust_controlled_host PASS elapsed={elapsed:.3}s");
}

#[test]
fn p1195_v04_negative_bad_source_preserves_rust_src() {
    let t0 = Instant::now();
    let dir = scratch("v04-neg");
    std::fs::create_dir_all(dir.join("agent")).expect("mkdir agent");
    std::fs::write(dir.join("agent/mod.at"), "").expect("write agent/mod.at");
    std::fs::write(
        dir.join("agent/host.at"),
        "pub fn ok_val() int { return 7 }\n",
    )
    .expect("write agent/host.at");
    std::fs::write(
        dir.join("main.at"),
        "use agent.host.ok_val\nfn main() int { return ok_val() }\n",
    )
    .expect("write main.at");
    let proof = dir.join("proof.json");
    let ok_out = run_auto(&dir, &["rust", "main.at"], &proof);
    assert!(ok_out.status.success(), "seed auto rust failed");

    let rust_src = dir.join("rust/src");
    let before = snapshot(&rust_src);
    std::fs::write(dir.join("main.at"), "fn main( { broken }\n").expect("write bad main.at");
    let bad_proof = dir.join("bad_proof.json");
    let bad_out = run_auto(&dir, &["rust", "main.at"], &bad_proof);
    assert!(!bad_out.status.success(), "bad source should fail");
    let after = snapshot(&rust_src);
    assert_eq!(before, after, "bad source must preserve rust/src");

    let _ = std::fs::remove_dir_all(&dir);
    let elapsed = t0.elapsed().as_secs_f64();
    eprintln!("[plan1195_cli] p1195_v04_negative_bad_source_preserves_rust_src PASS elapsed={elapsed:.3}s");
}

#[test]
fn p1195_v05_cli_auto_build_http_listen_and_shell_capture() {
    let t0 = Instant::now();
    let dir = scratch("v05-build");
    std::fs::write(
        dir.join("pac.at"),
        "name: \"p1195-v05\"\nlang: \"rust\"\nbackend: \"rust\"\napp(\"p1195-v05\") { recurse: true }\n",
    )
    .expect("write pac.at");
    std::fs::write(
        dir.join("main.at"),
        r#"use std.httpserver.http_listen_open
use std.httpserver.http_listen_port
use std.httpserver.http_accept_request
use std.httpserver.http_send_response
use std.httpserver.http_listen_close
use std.process.shell_capture
use std.text.contains as str_contains

fn main() int {
    let cap = shell_capture("echo cap_v05")
    if (!str_contains(cap, "cap_v05")) { return 1 }

    let lid = http_listen_open(0)
    if (lid <= 0) { return 2 }
    let port = http_listen_port(lid)
    print(`PORT:${port}`)

    let req = http_accept_request(lid, 3000)
    if (!req.ok || req.path != "/health") { return 3 }
    let _s = http_send_response(req.client_sock, 200, "text/plain", "ok1195")
    let _c = http_listen_close(lid)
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

    let exe = dir.join("rust/target/debug/p1195-v05.exe");
    let mut child = Command::new(&exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(&dir)
        .spawn()
        .expect("spawn v05");
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let port: u16 = line
        .trim()
        .strip_prefix("PORT:")
        .unwrap_or_else(|| panic!("expected PORT:<p>, got: {line:?}"))
        .parse()
        .unwrap();

    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp:?}");
    assert!(resp.ends_with("ok1195"), "resp={resp:?}");

    let status = child.wait().unwrap();
    assert!(status.success(), "exe failed: {status}");

    let _ = std::fs::remove_dir_all(&dir);
    let elapsed = t0.elapsed().as_secs_f64();
    eprintln!("[plan1195_cli] p1195_v05_cli_auto_build_http_listen_and_shell_capture PASS elapsed={elapsed:.3}s");
}
