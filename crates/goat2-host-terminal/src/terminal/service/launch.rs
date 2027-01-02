//! Starting a CLI whose arguments and environment must not reach herdr-core: a session's TUI hand-off, and the CLI a
//! cloud agent's terminal mirrors. hc stores and lists the argv and labels of every terminal, so both go through the
//! one-use relay (`terminal/tui.rs`).

use std::collections::BTreeMap;

use super::open::check_cwd;
use super::record::RelayedRole;
use super::{
    LABEL_ROLE, LABEL_TUI_ARGS, OpenOptions, TerminalError, TerminalInfo, TerminalService,
};
use crate::engine::TerminalLaunch;

impl TerminalService {
    /// Called only from the thread actor, after the idle engine has shut down.
    pub async fn open_tui(
        &self,
        thread_id: &str,
        cwd: &str,
        size: (u16, u16),
        launch: TerminalLaunch,
    ) -> Result<TerminalInfo, TerminalError> {
        self.open_relayed(thread_id, cwd, size, RelayedRole::Tui, launch)
            .await
    }

    /// Starts a CLI in a terminal that is mirrored to people (`goat2.role=mirror`). It holds no thread: no TUI marker is
    /// written, so the thread's engine stays free. `launch.display_args` is not used, because everything a listing would
    /// show of a mirrored CLI beside its program may hold the task.
    pub async fn open_mirror(
        &self,
        thread_id: &str,
        cwd: &str,
        size: (u16, u16),
        launch: TerminalLaunch,
    ) -> Result<TerminalInfo, TerminalError> {
        check_cwd(cwd).await?;
        self.open_relayed(thread_id, cwd, size, RelayedRole::Mirror, launch)
            .await
    }

    #[cfg(not(any(unix, windows)))]
    async fn open_relayed(
        &self,
        _thread_id: &str,
        _cwd: &str,
        _size: (u16, u16),
        _role: RelayedRole,
        _launch: TerminalLaunch,
    ) -> Result<TerminalInfo, TerminalError> {
        Err(TerminalError::Tui("start"))
    }

    #[cfg(any(unix, windows))]
    async fn open_relayed(
        &self,
        thread_id: &str,
        cwd: &str,
        size: (u16, u16),
        role: RelayedRole,
        launch: TerminalLaunch,
    ) -> Result<TerminalInfo, TerminalError> {
        use super::super::tui::{LAUNCH_FLAG, LAUNCH_SOCKET, Relay};
        // Engines merge the host environment and configured overrides before handing off.
        // Drop a copied VTE hint (preserving a distinct override), strip inherited NO_COLOR /
        // misleading COLORFGBG / outer TERM_PROGRAM hints, and default COLORTERM=truecolor.
        let mut launch = launch;
        sanitize_relayed_env(&mut launch.env, std::env::var_os("VTE_VERSION").as_deref());
        let host = match &self.launcher {
            Some(launcher) => launcher.clone(),
            None => std::env::current_exe().map_err(|_| TerminalError::Tui("start"))?,
        };
        // hc persists and lists argv: the CLI's arguments go through the relay only.
        let argv = [
            host.into_os_string(),
            LAUNCH_FLAG.into(),
            launch.program.into_os_string(),
        ]
        .into_iter()
        .map(|arg| arg.into_string().map_err(|_| TerminalError::Tui("start")))
        .collect::<Result<_, _>>()?;
        let mut labels = BTreeMap::from([(LABEL_ROLE.to_owned(), role.label().to_owned())]);
        if role == RelayedRole::Tui {
            let shown = serde_json::to_string(&launch.display_args)
                .map_err(|_| TerminalError::Tui("start"))?;
            labels.insert(LABEL_TUI_ARGS.to_owned(), shown);
        }
        self.client().await?;
        let options = OpenOptions {
            argv,
            labels,
            env: BTreeMap::new(),
        };
        if role == RelayedRole::Tui {
            // Always establish the fence before asking hc to spawn. If delivery is uncertain,
            // the next admission confirms the terminal state with hc before releasing the fence.
            self.create_tui_marker(thread_id)
                .map_err(|_| TerminalError::Tui("reserve"))?;
        }
        // A relay per attempt, bound when the attempt starts: its handshake deadline never runs
        // across a core restart (a refused attempt drops its relay; the launcher never ran).
        self.open_with_beside(thread_id, cwd, size, options, |attempt| {
            let relay = Relay::bind().map_err(|_| TerminalError::Tui("start"))?;
            attempt.env.insert(
                LAUNCH_SOCKET.to_owned(),
                relay.socket.to_string_lossy().into_owned(),
            );
            let (args, env) = (launch.args.clone(), launch.env.clone());
            Ok(async move {
                relay
                    .send(args, env)
                    .await
                    .map_err(|_| TerminalError::Tui("start"))
            })
        })
        .await
    }
}

#[cfg(any(unix, windows))]
fn sanitize_relayed_env(
    env: &mut BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    inherited_vte: Option<&std::ffi::OsStr>,
) {
    use super::super::tui::{is_colorterm_key, is_stripped_terminal_env};

    env.retain(|key, value| {
        if is_stripped_terminal_env(key) || (is_colorterm_key(key) && value.is_empty()) {
            return false;
        }
        if let Some(inherited) = inherited_vte {
            let vte = key == "VTE_VERSION"
                || cfg!(windows) && key.as_encoded_bytes().eq_ignore_ascii_case(b"VTE_VERSION");
            if vte && value.as_os_str() == inherited {
                return false;
            }
        }
        true
    });
    if !env
        .iter()
        .any(|(key, value)| is_colorterm_key(key) && !value.is_empty())
    {
        env.insert("COLORTERM".into(), "truecolor".into());
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::super::super::tui::STRIPPED_TERMINAL_ENV_KEYS;
    use super::*;
    use std::ffi::{OsStr, OsString};

    #[test]
    fn sanitize_relayed_env_strips_no_color_and_hints_and_defaults_colorterm() {
        let mut env: BTreeMap<OsString, OsString> = STRIPPED_TERMINAL_ENV_KEYS
            .into_iter()
            .map(|k| (k.into(), "1".into()))
            .chain(
                [("COLORTERM", ""), ("VTE_VERSION", "7600"), ("KEEP", "yes")]
                    .map(|(k, v)| (k.into(), v.into())),
            )
            .collect();
        sanitize_relayed_env(&mut env, Some(OsStr::new("7600")));
        for k in STRIPPED_TERMINAL_ENV_KEYS
            .into_iter()
            .chain(["VTE_VERSION"])
        {
            assert!(!env.contains_key(OsStr::new(k)));
        }
        assert_eq!(env[OsStr::new("COLORTERM")], "truecolor");
        assert_eq!(env[OsStr::new("KEEP")], "yes");
        let mut explicit = BTreeMap::from([(OsString::from("COLORTERM"), OsString::from("24bit"))]);
        sanitize_relayed_env(&mut explicit, None);
        assert_eq!(explicit[OsStr::new("COLORTERM")], "24bit");
    }
}
