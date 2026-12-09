//! 非 UI 语言执行入口（legacy AutoVM 执行臂已于 PLAN-1317 退役）。

use crate::AutoResult;

/// 复位脚本 argv 后，具名拒绝已退役的 legacy AutoVM 文件执行路径。
pub fn run_language_file(path: &str) -> AutoResult<String> {
    auto_lang_core::set_script_args(Vec::new());
    let _code =
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read file {path}: {e}"))?;
    Err("ace.run/vm-retired: legacy AutoVM language runner retired by PLAN-1317".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_language_file_resets_script_args_and_reports_vm_retired() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok.at");
        std::fs::write(&ok, "return 1\n").unwrap();

        auto_lang_core::set_script_args(vec!["previous-invocation-only".into()]);
        assert_eq!(
            auto_lang_core::script_args(),
            vec!["previous-invocation-only".to_string()]
        );
        let err = run_language_file(ok.to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("ace.run/vm-retired"), "{err}");
        assert!(
            auto_lang_core::script_args().is_empty(),
            "出口不得残留先前 argv"
        );

        // 读失败出口同样复位。
        auto_lang_core::set_script_args(vec!["previous-invocation-only".into()]);
        let missing = dir.path().join("missing.at");
        assert!(run_language_file(missing.to_str().unwrap()).is_err());
        assert!(
            auto_lang_core::script_args().is_empty(),
            "读失败出口不得残留先前 argv"
        );
    }
}
