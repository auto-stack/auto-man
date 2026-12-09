// PLAN-816 T-05 / PLAN-1316：桌面协议 client 冒烟=UI 域——ui-extra 门控。
// PLAN-1316 退役旧解释态 `--app386` 客户端路径，仅保留具名 `ace.ui/vm-retired` 拒绝合同验证。
#![cfg(feature = "ui-extra")]

#[test]
fn autodesk_client_app386_reports_vm_retired() {
    let exe = env!("CARGO_BIN_EXE_auto");
    let output = std::process::Command::new(exe)
        .args([
            "run",
            "--autodesk-client=autodesk-retired-smoke",
            "--app386=smoke-counter",
        ])
        .output()
        .expect("spawn auto --autodesk-client");
    assert!(
        !output.status.success(),
        "retired --app386 client must fail non-zero, status={}",
        output.status
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stderr.contains("ace.ui/vm-retired") || stdout.contains("ace.ui/vm-retired"),
        "expected ace.ui/vm-retired diagnostic; stdout={stdout:?} stderr={stderr:?}"
    );
}
