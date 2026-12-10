mod target;

use std::path::{Path, PathBuf};
use std::{env, fs, io, process};

fn app_directory(launcher: &Path) -> io::Result<PathBuf> {
    let name = launcher
        .file_stem()
        .and_then(|part| part.to_str())
        .filter(|name| {
            name.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
        });
    launcher
        .parent()
        .and_then(Path::parent)
        .zip(name)
        .map(|(root, id)| root.join("apps").join(id))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid launcher path"))
}

fn launch() -> io::Result<i32> {
    let launcher = env::current_exe()?;
    let app = app_directory(&launcher)?;
    let entrypoint = fs::read_to_string(app.join(target::TARGET_FILE))?;
    let program = target::app_executable(&app, &entrypoint)?;
    let status = process::Command::new(program)
        .args(env::args_os().skip(1))
        .status()?;
    Ok(status.code().unwrap_or(1))
}

fn main() -> process::ExitCode {
    match launch() {
        Ok(code) => process::exit(code),
        Err(error) => {
            eprintln!("AutoPacs could not launch the installed application. {error}");
            process::ExitCode::FAILURE
        }
    }
}
