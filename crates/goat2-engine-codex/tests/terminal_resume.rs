//! The interactive resume keeps the configuration GOAT's app-server runs with.

use std::ffi::OsString;

use goat2_engine_codex::engine::config_overrides;

fn words(text: &[&str]) -> Vec<OsString> {
    text.iter().map(OsString::from).collect()
}

#[test]
fn only_config_overrides_and_feature_toggles_reach_the_terminal_ui() {
    let launch = words(&[
        "-c",
        "model_reasoning_effort=high",
        "--listen",
        "stdio://",
        "--config=sandbox_mode=\"workspace-write\"",
        "-capproval_policy=never",
        "--enable",
        "web_search",
        "--disable=unified_exec",
        "--analytics-default-enabled",
        "-c",
    ]);
    assert_eq!(
        config_overrides(&launch),
        words(&[
            "-c",
            "model_reasoning_effort=high",
            "--config=sandbox_mode=\"workspace-write\"",
            "-capproval_policy=never",
            "--enable",
            "web_search",
            "--disable=unified_exec",
        ])
    );
}
