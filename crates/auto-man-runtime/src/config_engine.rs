//! PLAN-982（B-CONFIG-I，E7）：pac 配置求值的**引擎选择与观测**。
//!
//! 纪律（计划 §3.5 / B 切片）：
//! - 默认走显式 ACE（`ConfigEngineChoice::AceAv`），**不静默回退**——ACE 装了却
//!   失败时，错误具名上报（`ace.diagnostic/...`、`ace.host/...`），不会改用旧引擎；
//! - 宿主没装 ACE 执行桥时（库被无桥宿主链接，例如 `auto-man-runtime` 的
//!   lib 测试）才落到 legacy，且这条选择可观测、可显式覆盖；
//! - 覆盖入口：环境变量 `AUTO_CONFIG_ENGINE=av|legacy`，以及测试用的
//!   [`set_choice_for_test`]（进程内单值，测试串行化由调用方负责）。
//!
//! 观测（不是自报标签）：[`observation`] 返回**实际**派发过的次数——
//! ACE 成功/失败各计一次 ACE 派发，legacy 计一次 legacy 派发；`engine` 是本
//! 进程当前选择。

use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};

use auto_lang_core::ace_config::ConfigEngineChoice;
use auto_lang_core::config::AutoConfig;
use auto_lang_core::AutoResult;
use auto_val::Obj;

/// 覆盖值：0 = 按环境/桥自动，1 = 强制 ACE，2 = 强制 legacy。
static OVERRIDE: AtomicU8 = AtomicU8::new(0);
static ACE_DISPATCHES: AtomicU64 = AtomicU64::new(0);
static LEGACY_DISPATCHES: AtomicU64 = AtomicU64::new(0);

/// 校验后的配置引擎选择（显式 `legacy`/`vm` 或未知取值均具名拒绝，无静默回退）。
pub fn validated_choice() -> AutoResult<ConfigEngineChoice> {
    match OVERRIDE.load(Ordering::Relaxed) {
        1 => return Ok(ConfigEngineChoice::AceAv),
        2 => return Ok(ConfigEngineChoice::LegacyVm),
        _ => {}
    }
    if let Ok(v) = std::env::var("AUTO_CONFIG_ENGINE") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return match trimmed {
                "legacy" | "vm" => Err(format!(
                    "ace.config/legacy-retired: AUTO_CONFIG_ENGINE={trimmed} is retired on Windows; use `av`"
                )
                .into()),
                "av" | "ace" => Ok(ConfigEngineChoice::AceAv),
                other => Err(format!(
                    "ace.config/unknown-engine: unknown AUTO_CONFIG_ENGINE `{other}` (expected `av` or `ace`)"
                )
                .into()),
            };
        }
    }
    Ok(ConfigEngineChoice::AceAv)
}

/// 本进程这一跑用哪个引擎（显式覆盖 → 环境 → 默认 `AceAv`）。
pub fn choice() -> ConfigEngineChoice {
    validated_choice().unwrap_or(ConfigEngineChoice::AceAv)
}

/// 当前选择的引擎名（`av` / `legacy`），收据与日志用。
pub fn engine_name() -> &'static str {
    match choice() {
        ConfigEngineChoice::AceAv => "av",
        ConfigEngineChoice::LegacyVm => "legacy",
    }
}

/// 测试用进程内覆盖（`None` 恢复自动选择）。
pub fn set_choice_for_test(choice: Option<ConfigEngineChoice>) {
    let v = match choice {
        None => 0,
        Some(ConfigEngineChoice::AceAv) => 1,
        Some(ConfigEngineChoice::LegacyVm) => 2,
    };
    OVERRIDE.store(v, Ordering::Relaxed);
}

/// 一次配置求值的实际派发统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineObservation {
    /// 当前引擎名。
    pub engine: &'static str,
    /// ACE 派发次数（含失败）。
    pub ace_dispatches: u64,
    /// legacy 派发次数。
    pub legacy_dispatches: u64,
}

/// 读出观测计数（并给出当前引擎名）。
pub fn observation() -> EngineObservation {
    EngineObservation {
        engine: engine_name(),
        ace_dispatches: ACE_DISPATCHES.load(Ordering::Relaxed),
        legacy_dispatches: LEGACY_DISPATCHES.load(Ordering::Relaxed),
    }
}

/// 清零计数（测试用）。
pub fn reset_observation() {
    ACE_DISPATCHES.store(0, Ordering::Relaxed);
    LEGACY_DISPATCHES.store(0, Ordering::Relaxed);
}

fn note(choice: ConfigEngineChoice) {
    match choice {
        ConfigEngineChoice::AceAv => {
            ACE_DISPATCHES.fetch_add(1, Ordering::Relaxed);
        }
        ConfigEngineChoice::LegacyVm => {
            LEGACY_DISPATCHES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// 读一份 pac 文档（`pac.at`）——引擎按 [`validated_choice`]，不静默回退。
pub fn parse_file(path: &Path, args: &Obj) -> AutoResult<AutoConfig> {
    let engine = validated_choice()?;
    note(engine);
    AutoConfig::from_file_with_engine(path, args, engine)
}

/// 读一段配置源码——引擎按 [`validated_choice`]，不静默回退。
pub fn parse_code(code: impl Into<String>, args: &Obj) -> AutoResult<AutoConfig> {
    let engine = validated_choice()?;
    note(engine);
    AutoConfig::from_code_with_engine(code, args, engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 三个用例共享进程内的覆盖/计数，必须串行（互不干扰）。
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn p982_engine_choice_is_observable_and_overridable() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // 显式覆盖优先于环境与桥。
        set_choice_for_test(Some(ConfigEngineChoice::AceAv));
        assert_eq!(engine_name(), "av");
        set_choice_for_test(Some(ConfigEngineChoice::LegacyVm));
        assert_eq!(engine_name(), "legacy");
        set_choice_for_test(None);
        // 默认选择 ACE AV（不再静默回退 legacy）。
        assert_eq!(engine_name(), "av");
    }

    #[test]
    fn p982_engine_observation_counts_real_dispatches() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_observation();
        set_choice_for_test(Some(ConfigEngineChoice::LegacyVm));
        let err = parse_code("name: \"observed\"\n", &Obj::new())
            .map(|_| ())
            .expect_err("legacy VM config engine is retired in PLAN-1317");
        assert!(
            format!("{err}").contains("ace.config/vm-retired"),
            "expected ace.config/vm-retired, got {err}"
        );
        let obs = observation();
        assert_eq!(obs.legacy_dispatches, 1, "a legacy dispatch is counted");
        assert_eq!(obs.ace_dispatches, 0, "no ACE dispatch was attempted");
        set_choice_for_test(None);
    }

    #[test]
    fn p982_explicit_ace_without_a_bridge_is_a_named_failure() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_observation();
        set_choice_for_test(Some(ConfigEngineChoice::AceAv));
        let err = match parse_code("name: \"x\"\n", &Obj::new()) {
            Ok(_) => panic!("no executor installed: the ACE path must refuse by name"),
            Err(e) => e,
        };
        let msg = format!("{err}");
        assert!(
            msg.contains("executor-unregistered"),
            "expected the named host refusal, got {msg}"
        );
        assert_eq!(observation().ace_dispatches, 1);
        assert_eq!(observation().legacy_dispatches, 0, "no silent fallback");
        set_choice_for_test(None);
    }
    #[test]
    fn p982_explicit_engine_env_is_honoured() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_choice_for_test(None);
        std::env::set_var("AUTO_CONFIG_ENGINE", "legacy");
        let err = validated_choice().expect_err("legacy must be retired");
        assert!(format!("{err}").contains("ace.config/legacy-retired"));
        std::env::set_var("AUTO_CONFIG_ENGINE", "vm");
        let err_vm = validated_choice().expect_err("vm must be retired");
        assert!(format!("{err_vm}").contains("ace.config/legacy-retired"));
        std::env::set_var("AUTO_CONFIG_ENGINE", "av");
        assert_eq!(
            engine_name(),
            "av",
            "an explicit ACE selection must not be downgraded to legacy"
        );
        std::env::set_var("AUTO_CONFIG_ENGINE", "not-an-engine");
        let err_unk = validated_choice().expect_err("unknown engine must fail");
        assert!(format!("{err_unk}").contains("ace.config/unknown-engine"));
        std::env::remove_var("AUTO_CONFIG_ENGINE");
    }
}
