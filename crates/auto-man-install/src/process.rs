//! Running a host manager: structured argv, no shell, bounded captured output.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::contract::{ProcessOutcome, Result};

/// Longest prefix of each stream kept in a task record.
pub const TAIL_BYTES: usize = 4096;

/// Locate an executable on `PATH` (and `PATHEXT` on Windows).
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    if program.contains('/') || program.contains(std::path::MAIN_SEPARATOR) {
        let p = PathBuf::from(program);
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .map(|e| e.split(';').filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_else(|_| vec![".EXE".to_string()])
    } else {
        Vec::new()
    };
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let bare = dir.join(program);
        if exts.is_empty() {
            if bare.is_file() {
                return Some(bare);
            }
            continue;
        }
        for ext in &exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The last `TAIL_BYTES` of a stream, as kept in a task record.
pub fn tail(bytes: &[u8]) -> Option<String> {
    let start = bytes.len().saturating_sub(TAIL_BYTES);
    let text = String::from_utf8_lossy(&bytes[start..]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// A host-manager read must answer within this; beyond it the read failed.
/// (Measured: `reg.exe query` once sat for minutes under machine load.)
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper bound for one host-manager write (an installer may be slow).
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// Most kept from one stream; a faulty host cannot exhaust memory.
pub const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;
/// How long the pipes may stay open after the program exited. A grandchild
/// (an installer started by the host manager) can inherit the write ends.
pub const DRAIN_GRACE: Duration = Duration::from_secs(2);

fn read_all(mut stream: impl std::io::Read) -> Vec<u8> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = MAX_STREAM_BYTES.saturating_sub(buffer.len());
                buffer.extend_from_slice(&chunk[..n.min(room)]);
            }
        }
    }
    buffer
}

/// The reader's bytes, or nothing once the pipe outlives the grace period.
/// A reader left behind stays detached; it ends when the pipe closes.
fn drained(reader: Option<std::thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    let Some(reader) = reader else { return Vec::new() };
    let deadline = Instant::now() + DRAIN_GRACE;
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if reader.is_finished() {
        reader.join().unwrap_or_default()
    } else {
        Vec::new()
    }
}

/// Run `program argv...` with stdin closed, keep the whole output and stop
/// the program when it exceeds `timeout`. A timeout is a `ReadFailed`; it is
/// never an empty result.
pub fn run_capture(
    program: &PathBuf,
    argv: &[String],
    timeout: Duration,
) -> Result<(Option<i32>, Vec<u8>, Vec<u8>)> {
    let failed = |e: std::io::Error| {
        crate::contract::InstallError::new(
            crate::contract::Code::ReadFailed,
            format!("cannot run {}: {e}", program.display()),
        )
    };
    let mut child = Command::new(program)
        .args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    type Pipe = Box<dyn std::io::Read + Send>;
    let stdout: Pipe = child.stdout.take().map(|p| Box::new(p) as Pipe).unwrap_or_else(|| Box::new(std::io::empty()));
    let stderr: Pipe = child.stderr.take().map(|p| Box::new(p) as Pipe).unwrap_or_else(|| Box::new(std::io::empty()));
    let stdout = std::thread::spawn(move || read_all(stdout));
    let stderr = std::thread::spawn(move || read_all(stderr));
    let start = Instant::now();
    let exit_code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = drained(Some(stdout));
                let _ = drained(Some(stderr));
                return Err(failed(e));
            }
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = drained(Some(stdout));
            let _ = drained(Some(stderr));
            return Err(crate::contract::InstallError::new(
                crate::contract::Code::ReadFailed,
                format!(
                    "{} {} did not finish within {} s and was stopped",
                    program.display(),
                    argv.first().map(String::as_str).unwrap_or(""),
                    timeout.as_secs()
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = drained(Some(stdout));
    let err = drained(Some(stderr));
    Ok((exit_code, out, err))
}

/// Run `program argv...` and keep a bounded tail of each stream in the
/// returned outcome, whatever the exit code. This is the write path.
pub fn run(program: &PathBuf, argv: &[String]) -> Result<ProcessOutcome> {
    run_with_timeout(program, argv, WRITE_TIMEOUT)
}

/// Same as `run`, bounded by the read timeout.
pub fn run_read(program: &PathBuf, argv: &[String]) -> Result<ProcessOutcome> {
    run_with_timeout(program, argv, READ_TIMEOUT)
}

pub fn run_with_timeout(program: &PathBuf, argv: &[String], timeout: Duration) -> Result<ProcessOutcome> {
    let (exit_code, stdout, stderr) = run_capture(program, argv, timeout)?;
    Ok(ProcessOutcome {
        program: program.display().to_string(),
        argv: argv.to_vec(),
        exit_code,
        stdout_tail: tail(&stdout),
        stderr_tail: tail(&stderr),
    })
}
