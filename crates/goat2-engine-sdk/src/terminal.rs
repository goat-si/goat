//! The interactive CLI for a session GOAT's SDK or RPC engine owns
//! ([goat2_engine_api::EngineFactory::terminal_resume]), for the engines whose CLI reopens the
//! same native session: Pi (`pi --session <file>`) and Muse (`muse resume <uuid>`). Cursor and
//! OpenCode keep refusing: their CLIs' resume of an SDK-created session could not be checked.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use goat2_contracts::{EngineConfig, EngineDriver, EngineRef, RuntimeMode};
use goat2_engine_api::{EngineError, ProviderTarget, TerminalLaunch};

use crate::process::Launch;

fn unsupported() -> EngineError {
    EngineError::Unsupported("terminal_resume".into())
}

/// Shown in the terminal drawer when a Pi thread that is not on full access asks for the
/// terminal UI.
const PI_NEEDS_FULL_ACCESS: &str = "Pi's terminal UI cannot enforce this thread's approvals; \
     switch the thread to full access to open it in the terminal.";

/// The environment a terminal child of `launch` gets, as the Codex hand-off builds it: the
/// inherited variables and `env_set` over them, minus the removed names and prefixes.
fn effective_env(launch: &Launch) -> BTreeMap<OsString, OsString> {
    let removed = |key: &OsString| {
        launch.env_remove.contains(key)
            || launch
                .env_remove_prefixes
                .iter()
                .any(|prefix| key.as_encoded_bytes().starts_with(prefix.as_bytes()))
    };
    std::env::vars_os()
        .chain(launch.env_set.iter().cloned())
        .filter(|(key, _)| !removed(key))
        .collect()
}

/// `pi --session <file> [launch arguments]`: the session file GOAT's `--mode rpc` engine resumes
/// with `--session` (pi/session.rs, v1 provider-pi mcpInjection.ts:329), the instance's binary,
/// launch arguments (checked as for a session) and environment, without what only the RPC engine
/// uses: `--mode rpc`, GOAT's MCP extension and its `GOAT_*` variables. Pi has no runtime-mode
/// flag (`pi --help`): GOAT's extension enforces the thread's mode (`GOAT_PI_RUNTIME_MODE`,
/// pi/session.rs), and the terminal UI runs without it, so a thread on any mode but full access
/// is refused ([EngineError::NotAllowed]) instead of running ungated.
pub(crate) fn pi_launch(
    default_binary: &std::path::Path,
    target: &ProviderTarget,
    session: &EngineRef,
    engine: &EngineConfig,
) -> Result<TerminalLaunch, EngineError> {
    if session.driver != EngineDriver::Pi {
        return Err(unsupported());
    }
    let config = target.launch.as_ref();
    if engine.runtime_mode != RuntimeMode::FullAccess {
        return Err(EngineError::NotAllowed(PI_NEEDS_FULL_ACCESS.into()));
    }
    let args =
        crate::pi::resolve_launch_args(config.map(|l| l.args.as_slice()).unwrap_or(&[]), "Pi")
            .map_err(EngineError::StartFailed)?;
    let program = config
        .and_then(|l| l.binary.clone())
        .unwrap_or_else(|| default_binary.to_path_buf());
    let mut launch = Launch::new(program).without_host_identity();
    if let Some(config) = config {
        launch
            .env_set
            .extend(config.env.iter().map(|(k, v)| (k.into(), v.into())));
    }
    let mut argv: Vec<OsString> = vec!["--session".into(), session.id.clone().into()];
    argv.extend(args.into_iter().map(Into::into));
    Ok(TerminalLaunch {
        env: effective_env(&launch),
        program: launch.program,
        args: argv,
        display_args: vec!["--session".into(), session.id.clone()],
    })
}

/// `muse [launch arguments] --trust-workspace [--disable-sandbox] --permission-profile <p> resume
/// <uuid>`: the helper's `muse serve` launch (engine-helper muse/sdk.ts `museServeArgs`, v1
/// provider-muse sdk.ts) with the permission profile the helper sends at session start
/// (muse/index.ts: `:unrestricted` for full access, else `:ask-me`); the CLI refuses
/// `--approval-mode` next to a profile. Environment as the helper's `museEnvironment` (v1
/// `makeMuseEnvironment`): no `META_API_KEY` in any case, `MUSE_NO_AUTO_UPDATE=1`.
pub(crate) fn muse_launch(
    target: &ProviderTarget,
    session: &EngineRef,
    engine: &EngineConfig,
) -> Result<TerminalLaunch, EngineError> {
    if session.driver != EngineDriver::Muse {
        return Err(unsupported());
    }
    let config = target.launch.as_ref();
    let program = config
        .and_then(|l| l.binary.clone())
        .unwrap_or_else(|| PathBuf::from("muse"));
    let mut launch = Launch::new(program).without_host_identity();
    if let Some(config) = config {
        launch
            .env_set
            .extend(config.env.iter().map(|(k, v)| (k.into(), v.into())));
    }
    let mut env = effective_env(&launch);
    env.retain(|key, _| !key.to_string_lossy().eq_ignore_ascii_case("META_API_KEY"));
    env.insert("MUSE_NO_AUTO_UPDATE".into(), "1".into());
    let full_access = engine.runtime_mode == RuntimeMode::FullAccess;
    let mut args: Vec<OsString> = config
        .map(|l| l.args.iter().map(Into::into).collect())
        .unwrap_or_default();
    args.push("--trust-workspace".into());
    if full_access {
        args.push("--disable-sandbox".into());
    }
    args.extend([
        "--permission-profile".into(),
        if full_access {
            ":unrestricted"
        } else {
            ":ask-me"
        }
        .into(),
        "resume".into(),
        session.id.clone().into(),
    ]);
    Ok(TerminalLaunch {
        program: launch.program,
        args,
        env,
        display_args: vec!["resume".into(), session.id.clone()],
    })
}

#[cfg(test)]
mod tests {
    use goat2_contracts::{ModelSelection, ProviderInstanceId};
    use goat2_engine_api::{EngineFactory, LaunchSpec};

    use crate::{HelperFactory, HelperLaunch, PiFactory};

    use super::*;

    fn target(binary: &str, args: &[&str], env: &[(&str, &str)]) -> ProviderTarget {
        ProviderTarget {
            instance_id: ProviderInstanceId::new("second"),
            launch: Some(LaunchSpec {
                binary: Some(binary.into()),
                args: args.iter().map(|a| a.to_string()).collect(),
                env: env
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    fn engine(mode: RuntimeMode) -> EngineConfig {
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "second".into(),
            model_selection: ModelSelection {
                instance_id: "second".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: mode,
            cwd: "/work".into(),
        }
    }

    fn reference(driver: EngineDriver, id: &str) -> EngineRef {
        EngineRef {
            driver,
            id: id.into(),
        }
    }

    fn strings(args: &[OsString]) -> Vec<&str> {
        args.iter().map(|a| a.to_str().unwrap()).collect()
    }

    fn helper(driver: EngineDriver) -> HelperFactory {
        HelperFactory::new(driver, HelperLaunch::new("node", "/opt/helper/main.js")).unwrap()
    }

    const PI_SESSION: &str = "/home/u/.pi/agent/sessions/--work--/2026-11-30_s.jsonl";

    #[test]
    fn pi_resumes_its_session_file_with_the_instance_launch() {
        let factory = PiFactory::for_driver(EngineDriver::Pi).unwrap();
        let launch = factory
            .terminal_resume(
                &target(
                    "/opt/pi",
                    &["--model=sonnet", "--offline"],
                    &[
                        ("PI_KEY", "k"),
                        ("GOAT_MCP_URL", "http://x"),
                        ("GOAT2_HOST_TOKEN", "t"),
                    ],
                ),
                &reference(EngineDriver::Pi, PI_SESSION),
                &engine(RuntimeMode::FullAccess),
            )
            .unwrap();
        assert_eq!(launch.program, PathBuf::from("/opt/pi"));
        assert_eq!(
            strings(&launch.args),
            ["--session", PI_SESSION, "--model", "sonnet", "--offline"]
        );
        assert_eq!(launch.display_args, ["--session", PI_SESSION]);
        assert_eq!(launch.env.get(&OsString::from("PI_KEY")).unwrap(), "k");
        for name in ["GOAT_MCP_URL", "GOAT2_HOST_TOKEN"] {
            assert!(!launch.env.contains_key(&OsString::from(name)), "{name}");
        }
    }

    /// Pi's CLI has no permission flag: GOAT's RPC extension enforces the runtime mode, and the
    /// terminal UI runs without it. Only a full-access thread may open there.
    #[test]
    fn pi_refuses_every_mode_but_full_access_with_a_message_for_the_person() {
        let factory = PiFactory::for_driver(EngineDriver::Pi).unwrap();
        let session = reference(EngineDriver::Pi, PI_SESSION);
        for mode in [
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
        ] {
            assert_eq!(
                factory
                    .terminal_resume(
                        &target("/opt/pi", &[], &[]),
                        &session,
                        &engine(mode.clone())
                    )
                    .err(),
                Some(EngineError::NotAllowed(
                    "Pi's terminal UI cannot enforce this thread's approvals; switch the thread \
                     to full access to open it in the terminal."
                        .into()
                )),
                "{mode:?}"
            );
        }
        let full = factory
            .terminal_resume(
                &target("/opt/pi", &[], &[]),
                &session,
                &engine(RuntimeMode::FullAccess),
            )
            .unwrap();
        assert_eq!(strings(&full.args), ["--session", PI_SESSION]);
    }

    #[test]
    fn pi_refuses_omo_other_drivers_and_reserved_launch_arguments() {
        let omo = PiFactory::for_driver(EngineDriver::Omo).unwrap();
        let pi = PiFactory::for_driver(EngineDriver::Pi).unwrap();
        let plain = target("/opt/pi", &[], &[]);
        for (factory, session) in [
            (&omo, reference(EngineDriver::Omo, PI_SESSION)),
            (&pi, reference(EngineDriver::Omo, PI_SESSION)),
        ] {
            assert!(matches!(
                factory.terminal_resume(&plain, &session, &engine(RuntimeMode::Auto)),
                Err(EngineError::Unsupported(_))
            ));
        }
        assert!(matches!(
            pi.terminal_resume(
                &target("/opt/pi", &["--mode", "json"], &[]),
                &reference(EngineDriver::Pi, PI_SESSION),
                &engine(RuntimeMode::FullAccess)
            ),
            Err(EngineError::StartFailed(_))
        ));
        // The mode is checked first, so a thread that is not on full access hears the reason
        // it can fix, not the instance's launch-argument problem.
        assert!(matches!(
            pi.terminal_resume(
                &target("/opt/pi", &["--mode", "json"], &[]),
                &reference(EngineDriver::Pi, PI_SESSION),
                &engine(RuntimeMode::Auto)
            ),
            Err(EngineError::NotAllowed(_))
        ));
    }

    #[test]
    fn muse_resumes_with_the_serve_launch_and_the_thread_profile() {
        let factory = helper(EngineDriver::Muse);
        let id = "0b0e8a9e-1111-4222-8333-444455556666";
        let env = [
            ("META_API_KEY", "secret"),
            ("meta_api_key", "secret"),
            ("MUSE_X", "1"),
        ];
        let full = factory
            .terminal_resume(
                &target("/opt/muse", &["--base-url", "https://m"], &env),
                &reference(EngineDriver::Muse, id),
                &engine(RuntimeMode::FullAccess),
            )
            .unwrap();
        assert_eq!(full.program, PathBuf::from("/opt/muse"));
        assert_eq!(
            strings(&full.args),
            [
                "--base-url",
                "https://m",
                "--trust-workspace",
                "--disable-sandbox",
                "--permission-profile",
                ":unrestricted",
                "resume",
                id
            ]
        );
        assert_eq!(full.display_args, ["resume", id]);
        assert_eq!(full.env.get(&OsString::from("MUSE_X")).unwrap(), "1");
        assert_eq!(
            full.env
                .get(&OsString::from("MUSE_NO_AUTO_UPDATE"))
                .unwrap(),
            "1"
        );
        assert!(
            !full
                .env
                .keys()
                .any(|k| k.to_string_lossy().eq_ignore_ascii_case("META_API_KEY"))
        );
        let supervised = factory
            .terminal_resume(
                &target("/opt/muse", &[], &[]),
                &reference(EngineDriver::Muse, id),
                &engine(RuntimeMode::ApprovalRequired),
            )
            .unwrap();
        assert_eq!(
            strings(&supervised.args),
            [
                "--trust-workspace",
                "--permission-profile",
                ":ask-me",
                "resume",
                id
            ]
        );
    }

    #[test]
    fn helper_engines_without_a_checked_resume_refuse() {
        for driver in [EngineDriver::Cursor, EngineDriver::Opencode] {
            let factory = helper(driver.clone());
            assert!(matches!(
                factory.terminal_resume(
                    &target("/opt/x", &[], &[]),
                    &reference(driver, "id"),
                    &engine(RuntimeMode::Auto)
                ),
                Err(EngineError::Unsupported(_))
            ));
        }
        assert!(matches!(
            helper(EngineDriver::Muse).terminal_resume(
                &target("/opt/muse", &[], &[]),
                &reference(EngineDriver::Cursor, "id"),
                &engine(RuntimeMode::Auto)
            ),
            Err(EngineError::Unsupported(_))
        ));
    }
}
