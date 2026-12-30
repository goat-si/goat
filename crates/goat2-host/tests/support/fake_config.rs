//! The configuration of a real server that a test starts on the fake engine.

use std::path::Path;

use goat2_host::config::{EngineChoice, HostConfig};

/// A server on `dir`, any free port and the token `ui-secret`. A test replaces the fields it is about.
pub fn fake_config(dir: &Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    }
}
