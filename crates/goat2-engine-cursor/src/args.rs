//! The program, arguments and environment of a `cursor-agent` process.
//!
//! [base_launch] is shared by every process this driver starts (a turn, `create-chat`, `status`,
//! `--list-models`, `login`, `logout`): the instance's binary (default [DEFAULT_PROGRAM], looked up on
//! the child's PATH), its launch arguments first, its environment, never the host's own identity
//! (`GOAT_*`, host runtime variables), and `NO_COLOR=1` so text output parses without ANSI codes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_engine_api::LaunchSpec;
use goat2_engine_sdk::process::Launch;

/// The CLI's own name. The installer links both `cursor-agent` and `agent` to one program; GOAT uses
/// `cursor-agent`, which no other tool on PATH is likely to claim (Cursor's worker reference).
pub const DEFAULT_PROGRAM: &str = "cursor-agent";

/// The program an instance runs: its configured binary, else [DEFAULT_PROGRAM].
pub fn program(launch: Option<&LaunchSpec>) -> PathBuf {
    launch
        .and_then(|launch| launch.binary.clone())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_PROGRAM))
}

/// A launch of the instance's program with its launch arguments and environment, in `cwd` when set.
/// Callers append their own arguments with [Launch::arg].
pub fn base_launch(launch: Option<&LaunchSpec>, cwd: Option<&Path>) -> Launch {
    let mut base = Launch::new(program(launch)).without_host_identity();
    if let Some(launch) = launch {
        base.args.extend(launch.args.iter().map(OsString::from));
        base.env_set.extend(
            launch
                .env
                .iter()
                .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        );
    }
    base.env_set.push(("NO_COLOR".into(), "1".into()));
    base.cwd = cwd.map(Path::to_path_buf);
    base
}

/// Build an auxiliary CLI command with the same instance settings as a turn.
pub fn auxiliary_launch(launch: Option<&LaunchSpec>, cwd: Option<&Path>, command: &str) -> Launch {
    base_launch(launch, cwd).arg(command)
}

#[cfg(test)]
mod base_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn the_instance_binary_arguments_and_environment_come_first() {
        let spec = LaunchSpec {
            binary: Some("/opt/cursor/agent".into()),
            args: vec!["--endpoint".into(), "https://example.test".into()],
            env: BTreeMap::from([("CURSOR_API_KEY".to_owned(), "k".to_owned())]),
        };
        let launch = base_launch(Some(&spec), Some(Path::new("/w"))).arg("status");
        assert_eq!(launch.program, PathBuf::from("/opt/cursor/agent"));
        assert_eq!(
            launch.args,
            ["--endpoint", "https://example.test", "status"]
        );
        assert!(
            launch
                .env_set
                .contains(&("CURSOR_API_KEY".into(), "k".into()))
        );
        assert!(launch.env_set.contains(&("NO_COLOR".into(), "1".into())));
        assert_eq!(launch.cwd.as_deref(), Some(Path::new("/w")));
        assert!(
            launch
                .env_remove_prefixes
                .iter()
                .any(|prefix| prefix == "GOAT_")
        );
        assert_eq!(
            base_launch(None, None).program,
            PathBuf::from(DEFAULT_PROGRAM)
        );
    }
}
