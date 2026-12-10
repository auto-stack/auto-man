use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=launcher/main.rs");
    println!("cargo:rerun-if-changed=launcher/target.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"))
        .join("auto-pacs-launcher.exe");
    let status = Command::new(env::var_os("RUSTC").expect("Cargo Rust compiler"))
        .arg("--target")
        .arg(env::var_os("TARGET").expect("Cargo target"))
        .args([
            "--edition=2021",
            "--crate-name",
            "auto_pacs_launcher",
            "-C",
            "opt-level=z",
            "-C",
            "panic=abort",
            "-C",
            "strip=symbols",
            "launcher/main.rs",
            "-o",
        ])
        .arg(output)
        .status()
        .expect("run the Rust compiler for the AutoPacs launcher");
    assert!(status.success(), "building the AutoPacs launcher failed");
}
