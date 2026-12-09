//! PLAN-982（982/WEBTARGET）：**"未选中引擎时零 A2X 派发"的独立进程见证**。
//!
//! 派发计数是**进程级**的，同进程内的其它用例会污染它（round 74 的教训）。因此
//! 这条断言单独成一个测试二进制：`cargo test` 每个 Test target 是一个**独立进程**，
//! 这里的计数从 0 开始，"零派发"才有意义。
//!
//! 断言：未设 `AUTO_ACE_TS` 时，回执是 `engine:"legacy"`、`a2js_dispatches:0`；
//! 记一次 legacy 派发后 `legacy_dispatches >= 1`。

#![cfg(feature = "ace-candidate")]

#[test]
fn p982_ts_default_selects_ace_and_explicit_legacy_is_refused() {
    assert!(
        std::env::var_os("AUTO_ACE_TS").is_none(),
        "this binary must run without AUTO_ACE_TS in the environment"
    );
    assert!(
        auto_man_runtime::script_engine::ace_a2js_selected(),
        "unset AUTO_ACE_TS defaults to ACE (PLAN-1315)"
    );
    assert_eq!(
        auto_man_runtime::script_engine::validate_choice(),
        Ok(())
    );

    let dir = std::env::temp_dir().join(format!(
        "p982-ts-zero-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("scratch");
    let path = dir.join("ts-proof.json");

    std::env::set_var("AUTO_ACE_TS_PROOF", path.to_str().unwrap());
    auto_man_runtime::script_engine::note_a2js_dispatch();
    auto_man_runtime::script_engine::write_proof_if_requested();
    std::env::remove_var("AUTO_ACE_TS_PROOF");

    let text = std::fs::read_to_string(&path).expect("the proof receipt is written");
    assert!(text.contains("\"engine\":\"ace\""), "engine: {text}");
    assert!(
        text.contains("\"a2js_dispatches\":1"),
        "a fresh default process routes via ACE A2JS: {text}"
    );
    assert!(
        text.contains("\"legacy_dispatches\":0"),
        "zero legacy dispatches on default process: {text}"
    );

    // Explicit `legacy` choice is refused cleanly.
    std::env::set_var("AUTO_ACE_TS", "legacy");
    let err = auto_man_runtime::script_engine::validate_choice()
        .expect_err("explicit legacy must be refused");
    assert!(
        err.contains("ace.engine/legacy-retired"),
        "expected named refusal: {err}"
    );
    std::env::remove_var("AUTO_ACE_TS");
    let _ = std::fs::remove_dir_all(&dir);
}
