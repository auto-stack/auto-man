use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path, ptr};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_EXPAND_SZ, RRF_NOEXPAND,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use crate::contract::{Code, InstallError, Result};

const LIMIT: usize = 32_767;

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn path_error(message: impl std::fmt::Display) -> InstallError {
    InstallError::new(
        Code::ProviderFailed,
        format!("cannot register the AutoPacs user PATH: {message}"),
    )
}

fn expand(value: &str) -> Option<String> {
    let source = wide(value);
    // SAFETY: the source is NUL terminated. A zero-size call obtains the required buffer size.
    let size = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), ptr::null_mut(), 0) };
    if size == 0 || size as usize > LIMIT {
        return None;
    }
    let mut buffer = vec![0; size as usize];
    // SAFETY: the writable buffer has the supplied capacity.
    let copied = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), buffer.as_mut_ptr(), size) };
    (0 < copied && copied <= size).then(|| String::from_utf16_lossy(&buffer[..copied as usize - 1]))
}

fn append_bin(current: &str, comparable: &str, bin: &str) -> Option<String> {
    let normalize = |path: &str| {
        path.trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_lowercase()
    };
    let expected = normalize(bin);
    if comparable
        .split(';')
        .any(|entry| normalize(entry) == expected)
    {
        return None;
    }
    let separator = if current.is_empty() || current.ends_with(';') {
        ""
    } else {
        ";"
    };
    Some(format!("{current}{separator}{bin}"))
}

pub(super) fn register_bin(bin: &Path) -> Result<()> {
    let key = wide("Environment");
    let name = wide("Path");
    let mut original = vec![0u16; LIMIT + 1];
    let mut bytes = (original.len() * 2) as u32;
    let mut kind = REG_EXPAND_SZ;
    // SAFETY: names are NUL terminated, and the writable buffer has the supplied capacity.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_NOEXPAND | RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            &mut kind,
            original.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let current = match status {
        ERROR_SUCCESS if bytes % 2 == 0 => {
            let raw = &original[..bytes as usize / 2];
            String::from_utf16(raw.strip_suffix(&[0]).unwrap_or(raw)).map_err(path_error)?
        }
        ERROR_FILE_NOT_FOUND => {
            kind = REG_EXPAND_SZ;
            String::new()
        }
        _ => return Err(path_error(std::io::Error::from_raw_os_error(status as i32))),
    };
    let comparison = if kind == REG_EXPAND_SZ {
        expand(&current)
    } else {
        None
    };
    let bin = bin
        .to_str()
        .ok_or_else(|| path_error("installation path is not valid Unicode"))?;
    let Some(updated) = append_bin(&current, comparison.as_deref().unwrap_or(&current), bin) else {
        return Ok(());
    };
    let data = wide(updated);
    if data.len() > LIMIT + 1 {
        return Err(path_error("the resulting PATH exceeds the Windows limit"));
    }
    // SAFETY: names and data are NUL terminated; byte count includes the terminating NUL.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            kind,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(path_error(std::io::Error::from_raw_os_error(status as i32)));
    }
    // SAFETY: key remains live for the synchronous broadcast to refresh shell environments.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            key.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            100,
            ptr::null_mut(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::append_bin;

    #[test]
    fn adds_only_one_bin_and_preserves_expandable_entries() {
        assert_eq!(
            append_bin(r"%USERPROFILE%\bin;", r"C:\User\bin;", r"D:\Tools\auto\bin"),
            Some(r"%USERPROFILE%\bin;D:\Tools\auto\bin".into())
        );
        assert_eq!(
            append_bin(
                r"%LOCALAPPDATA%\auto\bin",
                r#"c:/user/local/AUTO/BIN/"#,
                r"C:\User\Local\auto\bin"
            ),
            None
        );
    }
}
