//! 非 UI 语言执行入口（委托已安装的 ACE AV 执行桥）。

use crate::AutoResult;
use auto_host_runtime::{AceEngineChoice, AceOutcome, AceRequest, AceValue};

fn render_ace_value(v: AceValue) -> String {
    match v {
        AceValue::Unit => String::new(),
        AceValue::Bool(b) => b.to_string(),
        AceValue::I8(n) => n.to_string(),
        AceValue::U8(n) => n.to_string(),
        AceValue::I32(n) => n.to_string(),
        AceValue::U32(n) => n.to_string(),
        AceValue::I64(n) => n.to_string(),
        AceValue::U64(n) => n.to_string(),
        AceValue::F32(n) => n.to_string(),
        AceValue::F64(n) => n.to_string(),
        AceValue::Char(c) => c.to_string(),
        AceValue::Opaque(kind) => format!("<{kind}>"),
    }
}

/// 复位脚本 argv 后，通过已安装的 ACE AV 执行器运行指定 `.at` 文件。
pub fn run_language_file(path: &str) -> AutoResult<String> {
    auto_host_runtime::set_script_args(Vec::new());
    let code =
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read file {path}: {e}"))?;
    if !auto_host_runtime::ace_executor_installed() {
        return Err("ace.run/no-executor: ACE executor bridge is not installed".into());
    }
    let req = AceRequest::simple(&code);
    let report = auto_host_runtime::run_ace(AceEngineChoice::AceAV, &req);
    match report.outcome {
        AceOutcome::Success { value, .. } => Ok(render_ace_value(value)),
        AceOutcome::Diagnostic {
            stage,
            code,
            message,
            ..
        } => Err(format!("{code} ({stage}): {message}").into()),
        AceOutcome::Denied { code, message } | AceOutcome::HostFailure { code, message } => {
            Err(format!("{code}: {message}").into())
        }
        AceOutcome::ResourceDenied { kind, message } => {
            Err(format!("ace.resource/{kind}: {message}").into())
        }
        AceOutcome::Cancelled => Err("ace.cancelled: execution cancelled".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_language_file_resets_script_args_and_requires_executor() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok.at");
        std::fs::write(&ok, "return 1\n").unwrap();

        auto_host_runtime::set_script_args(vec!["previous-invocation-only".into()]);
        assert_eq!(
            auto_host_runtime::script_args(),
            vec!["previous-invocation-only".to_string()]
        );
        let err = run_language_file(ok.to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("ace.run/no-executor"), "{err}");
        assert!(
            auto_host_runtime::script_args().is_empty(),
            "出口不得残留先前 argv"
        );

        // 读失败出口同样复位。
        auto_host_runtime::set_script_args(vec!["previous-invocation-only".into()]);
        let missing = dir.path().join("missing.at");
        assert!(run_language_file(missing.to_str().unwrap()).is_err());
        assert!(
            auto_host_runtime::script_args().is_empty(),
            "读失败出口不得残留先前 argv"
        );
    }
}
