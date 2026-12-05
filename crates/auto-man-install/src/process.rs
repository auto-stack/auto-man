//! Running a host manager: structured argv, no shell, bounded captured output.

use std::path::PathBuf;
use std::process::{Command, Stdio};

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

fn tail(bytes: &[u8]) -> Option<String> {
    let start = bytes.len().saturating_sub(TAIL_BYTES);
    let text = String::from_utf8_lossy(&bytes[start..]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Run `program argv...` to completion with stdin closed. Returns the outcome
/// whatever the exit code; only a failure to start the program is an error.
pub fn run(program: &PathBuf, argv: &[String]) -> Result<ProcessOutcome> {
    let out = Command::new(program)
        .args(argv)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            crate::contract::InstallError::new(
                crate::contract::Code::ReadFailed,
                format!("cannot run {}: {e}", program.display()),
            )
        })?;
    Ok(ProcessOutcome {
        program: program.display().to_string(),
        argv: argv.to_vec(),
        exit_code: out.status.code(),
        stdout_tail: tail(&out.stdout),
        stderr_tail: tail(&out.stderr),
    })
}
