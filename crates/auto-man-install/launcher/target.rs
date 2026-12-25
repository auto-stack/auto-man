use std::{
    io,
    path::{Path, PathBuf},
};

pub const TARGET_FILE: &str = ".auto-launch-target";

pub fn app_executable(app: &Path, entrypoint: &str) -> io::Result<PathBuf> {
    if entrypoint.split('/').any(|part| {
        part.is_empty()
            || part.ends_with(['.', ' '])
            || part.chars().any(|c| {
                c.is_control() || matches!(c, '\\' | ':' | '"' | '<' | '>' | '|' | '?' | '*')
            })
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid installed entry point",
        ));
    }
    #[cfg(windows)]
    if !Path::new(entrypoint)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid installed entry point",
        ));
    }
    Ok(app.join(entrypoint))
}
