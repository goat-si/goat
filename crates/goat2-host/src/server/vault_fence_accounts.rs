//! Reads the provider accounts for the Vault fence. The fence lies in goat2-host-projects and the accounts in
//! goat2-host-engines, and neither knows the other.

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::EngineDriver;
use goat2_host_engines::engine::sdk::{CURSOR_PROGRAM, cursor_program};
use goat2_host_engines::providers::fence_choices::{HostProgram, chosen};
use goat2_host_projects::vault_fence::AskChosen;

use crate::config::HostConfig;

/// Nothing is read before somebody asks. It needs no runtime.
pub fn vault_fence_accounts(cfg: &HostConfig, data_dir: &Path) -> AskChosen {
    let programs = host_programs(cfg);
    let data_dir = data_dir.to_path_buf();
    Arc::new(move || chosen(&data_dir, &programs))
}

/// The programs that the environment of this host names, as `built_in_factories` hands them to the drivers.
fn host_programs(cfg: &HostConfig) -> Vec<HostProgram> {
    use EngineDriver::{Antigravity, ClaudeAgent, Codex, Cursor, Fx, Grok};
    [
        ("GOAT2_CODEX_BIN", Codex, cfg.codex_bin.clone()),
        ("GOAT2_CLAUDE_BIN", ClaudeAgent, cfg.claude_bin.clone()),
        ("GOAT2_GROK_BIN", Grok, cfg.grok_bin.clone()),
        ("GOAT2_FX_BIN", Fx, cfg.fx_bin.clone()),
        (
            "GOAT2_ANTIGRAVITY_BIN",
            Antigravity,
            cfg.antigravity_bin.clone(),
        ),
        // The driver reads this one itself.
        (CURSOR_PROGRAM, Cursor, cursor_program()),
    ]
    .into_iter()
    .filter_map(|(variable, driver, program)| {
        let driver = driver.driver_kind();
        Some(HostProgram {
            variable,
            driver,
            program: program?,
        })
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_program_of_the_host_config_is_among_the_choices() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = crate::server::test_support::fake_cfg(dir.path(), 0);
        for (variable, program) in [
            ("GOAT2_CODEX_BIN", &mut cfg.codex_bin),
            ("GOAT2_CLAUDE_BIN", &mut cfg.claude_bin),
            ("GOAT2_GROK_BIN", &mut cfg.grok_bin),
            ("GOAT2_FX_BIN", &mut cfg.fx_bin),
            ("GOAT2_ANTIGRAVITY_BIN", &mut cfg.antigravity_bin),
        ] {
            *program = Some(dir.path().join(variable));
        }
        let programs = host_programs(&cfg);
        let own = programs
            .iter()
            .filter(|host| host.variable != CURSOR_PROGRAM);
        let own: Vec<_> = own.map(|host| (host.driver, &host.program)).collect();
        let expected = ["codex", "claudeAgent", "grok", "fx", "antigravity"];
        assert_eq!(
            own.iter().map(|(driver, _)| *driver).collect::<Vec<_>>(),
            expected
        );
        for host in programs
            .iter()
            .filter(|host| host.variable != CURSOR_PROGRAM)
        {
            assert_eq!(host.program, dir.path().join(host.variable));
        }
    }
}
