//! The program, arguments and environment of a `cursor-agent` process.
//!
//! [base_launch] is shared by every process this driver starts (a turn, `create-chat`, `status`,
//! `--list-models`, `login`, `logout`): the instance's binary (default [DEFAULT_PROGRAM], looked up on
//! the child's PATH), its launch arguments first, its environment, never the host's own identity
//! (`GOAT_*`, host runtime variables), and `NO_COLOR=1` so text output parses without ANSI codes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_engine_api::{LaunchSpec, ProviderTarget};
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
    let mut base = Launch::new(program(launch))
        .without_host_identity()
        .without_unrelated_provider_credentials(&["CURSOR_API_KEY", "CURSOR_AUTH_TOKEN"]);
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

/// The private Cursor config folder of an instance with its own home (`<home>/cursor`, created mode
/// 0700; a symlink is refused), or None for an instance without one, which keeps the person's own
/// Cursor config and sign-in. Sessions, probes, sign-in and sign-out all resolve it here, so they see
/// the same account.
pub fn config_dir(target: Option<&ProviderTarget>) -> Result<Option<PathBuf>, String> {
    let Some(home) = target.and_then(|target| target.home.as_ref()) else {
        return Ok(None);
    };
    let dir = home.join("cursor");
    if std::fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err("Cursor's private config folder is a symbolic link.".into());
    }
    goat2_engine_api::private_fs::create_private_dir_all(&dir)
        .map_err(|_| "Cursor's private config folder could not be created.".to_owned())?;
    Ok(Some(dir))
}

/// A CLI command (`status`, `--list-models`, `login`, ...) of one instance: [base_launch] with its
/// private `CURSOR_CONFIG_DIR` set last, so an instance environment cannot point it elsewhere.
pub fn instance_command(target: &ProviderTarget, command: &str) -> Result<Launch, String> {
    let mut launch = base_launch(target.launch.as_ref(), None).arg(command);
    if let Some(dir) = config_dir(Some(target))? {
        launch
            .env_set
            .push(("CURSOR_CONFIG_DIR".into(), dir.into_os_string()));
    }
    Ok(launch)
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
    fn target(home: Option<PathBuf>) -> ProviderTarget {
        ProviderTarget {
            instance_id: "cursor-2".into(),
            launch: Some(LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: BTreeMap::from([("CURSOR_CONFIG_DIR".to_owned(), "/elsewhere".to_owned())]),
            }),
            home,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    fn config_of(launch: &Launch) -> Option<std::ffi::OsString> {
        launch
            .env_set
            .iter()
            .rev()
            .find(|(name, _)| name == "CURSOR_CONFIG_DIR")
            .map(|(_, value)| value.clone())
    }

    #[test]
    fn each_private_home_gets_its_own_config_dir_on_every_command() {
        let dir = tempfile::tempdir().unwrap();
        let a = target(Some(dir.path().join("a")));
        let b = target(Some(dir.path().join("b")));
        let a_dir = config_dir(Some(&a)).unwrap().unwrap();
        assert_eq!(a_dir, dir.path().join("a/cursor"));
        assert!(a_dir.is_dir());
        assert_ne!(config_dir(Some(&b)).unwrap(), Some(a_dir.clone()));
        for command in ["status", "login", "logout", "--list-models"] {
            let launch = instance_command(&a, command).unwrap();
            assert_eq!(
                config_of(&launch),
                Some(a_dir.clone().into_os_string()),
                "{command}"
            );
        }
        // The default instance keeps whatever its environment says (the person's own config).
        assert_eq!(config_dir(Some(&target(None))).unwrap(), None);
        assert_eq!(
            config_of(&instance_command(&target(None), "status").unwrap()),
            Some("/elsewhere".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_dir_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        std::fs::create_dir_all(dir.path().join("other")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("other"), dir.path().join("home/cursor"))
            .unwrap();
        assert!(config_dir(Some(&target(Some(dir.path().join("home"))))).is_err());
    }
}
