use std::path::{Component, Path, PathBuf, Prefix};

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::index::RuntimeRequirement;
use crate::contract::{Code, InstallError, Result};

pub fn drive_letter(path: &Path) -> Option<char> {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) => Some(char::from(letter).to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

pub fn drives() -> Vec<char> {
    // SAFETY: GetLogicalDrives takes no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|&letter| {
            let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
            // SAFETY: root is a live, NUL-terminated drive-root string.
            mask & (1 << (letter - b'A')) != 0
                && unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED
        })
        .map(char::from)
        .collect()
}

fn get_value(root: HKEY, path: &str, name: &str, kind: u32, buffer: &mut [u8]) -> Option<usize> {
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut bytes = buffer.len() as u32;
    // SAFETY: both names are NUL terminated, and bytes describes the supplied buffer.
    let status = unsafe {
        RegGetValueW(
            root,
            path.as_ptr(),
            name.as_ptr(),
            kind,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (status == ERROR_SUCCESS && bytes as usize <= buffer.len()).then_some(bytes as usize)
}

fn webview2() -> bool {
    const KEY: &str =
        r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    [
        (HKEY_CURRENT_USER, 0),
        (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6432KEY),
        (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6464KEY),
    ]
    .into_iter()
    .any(|(root, view)| {
        let mut buffer = [0; 128];
        let Some(len) = get_value(root, KEY, "pv", view | RRF_RT_REG_SZ, &mut buffer) else {
            return false;
        };
        let value: Vec<_> = buffer[..len]
            .chunks_exact(2)
            .map(|part| u16::from_le_bytes([part[0], part[1]]))
            .collect();
        String::from_utf16_lossy(&value)
            .trim_end_matches('\0')
            .split('.')
            .any(|part| part.parse::<u32>().is_ok_and(|n| n != 0))
    })
}

fn vc_runtime() -> bool {
    const KEY: &str = r"Software\Microsoft\VisualStudio\14.0\VC\Runtimes\x64";
    [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY]
        .into_iter()
        .any(|view| {
            let read = |name| {
                let mut buffer = [0; 4];
                get_value(
                    HKEY_LOCAL_MACHINE,
                    KEY,
                    name,
                    view | RRF_RT_REG_DWORD,
                    &mut buffer,
                )
                .filter(|&len| len == 4)
                .map(|_| u32::from_le_bytes(buffer))
            };
            read("Installed") == Some(1)
                && read("Major")
                    .zip(read("Minor"))
                    .is_some_and(|version| version >= (14, 20))
        })
        || std::env::var_os("SystemRoot").is_some_and(|root| {
            let directory = PathBuf::from(root).join("System32");
            directory.join("vcruntime140.dll").is_file()
                && directory.join("vcruntime140_1.dll").is_file()
        })
}

pub fn verify_runtime(requirements: &[RuntimeRequirement]) -> Result<()> {
    for requirement in requirements {
        let available = match requirement.id.as_str() {
            "windows-webview2" => webview2(),
            "windows-vc-runtime-x64" => vc_runtime(),
            _ => false,
        };
        if !available {
            return Err(InstallError::new(
                Code::ProviderUnavailable,
                format!("required runtime unavailable: {}", requirement.name),
            ));
        }
    }
    Ok(())
}
