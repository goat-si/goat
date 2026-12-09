//! PERF-P0-09 slice 3: Codex loads a project's `.codex/config.toml` (its `mcp_servers` included)
//! only for a folder the person marked `trust_level = "trusted"` in their own config; measured
//! with codex-cli 0.175.0 `app-server`
//! (docs/design/devlog/2026-12-10-perf-p0-09-project-mcp-trust.md). GOAT's launch never adds a
//! trust override of its own.

use std::path::PathBuf;

use crate::engine::{CodexEngineOptions, base_launch};
use crate::home_layout::HomeLayout;

fn words(launch: &crate::process::Launch) -> Vec<String> {
    launch
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .chain(launch.env_set.iter().flat_map(|(k, v)| {
            [
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            ]
        }))
        .collect()
}

#[test]
fn the_app_server_launch_never_trusts_a_project_for_the_person() {
    let options = CodexEngineOptions::default();
    let overlay = HomeLayout::AuthOverlay {
        shared: PathBuf::from("/home/p/.codex"),
        effective: PathBuf::from("/data/provider-homes/codex-2"),
    };
    for layout in [None, Some(&overlay)] {
        let launch = base_launch(&options, &options.program, PathBuf::from("/repo"), layout);
        let words = words(&launch);
        assert!(
            !words
                .iter()
                .any(|w| w.contains("trust_level") || w.starts_with("projects.")),
            "{words:?}"
        );
    }
}

