//! Opening, launching (TUI) and restarting this host's terminals.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;

use super::super::client::{HcClient, HcError};
use super::hc_process::is_holder_refusal;
use super::{
    LABEL_AGENT_OWNER, LABEL_DATA, LABEL_ROLE, LABEL_THREAD, LABEL_TUI_ARGS, OpenCell, OpenOptions,
    TUI_ROLE, TerminalError, TerminalInfo, TerminalService, brain_holds, check_address, tui_record,
};

impl TerminalService {
    /// Starts an agent-owned terminal (MCP `terminal.open`) labelled with `goat2.agent_owner`.
    pub async fn open_agent(
        &self,
        thread_id: &str,
        cwd: &str,
        env: BTreeMap<String, String>,
        owner: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalInfo, TerminalError> {
        check_cwd(cwd).await?;
        let mut labels = BTreeMap::new();
        labels.insert(LABEL_AGENT_OWNER.to_owned(), owner.to_owned());
        self.open_with(
            thread_id,
            cwd,
            (cols, rows),
            OpenOptions {
                argv: Vec::new(),
                labels,
                env,
            },
        )
        .await
    }

    /// Current clear-generation for `address` (bumped on every `clear`).
    pub fn generation(&self, address: &str) -> u64 {
        *self
            .generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(address)
            .unwrap_or(&0)
    }

    /// Starts a terminal for a thread (the machine's shell when `argv` is empty) and attaches to it.
    pub async fn open(
        &self,
        thread_id: &str,
        cwd: &str,
        argv: Vec<String>,
        cols: u16,
        rows: u16,
    ) -> Result<TerminalInfo, TerminalError> {
        self.open_with(
            thread_id,
            cwd,
            (cols, rows),
            OpenOptions {
                argv,
                ..Default::default()
            },
        )
        .await
    }

    async fn open_with(
        &self,
        thread_id: &str,
        cwd: &str,
        (cols, rows): (u16, u16),
        options: OpenOptions,
    ) -> Result<TerminalInfo, TerminalError> {
        self.open_with_beside(thread_id, cwd, (cols, rows), options, |_| {
            Ok(std::future::ready(Ok(())))
        })
        .await
    }

    /// [Self::open_with], with `beside` run next to each `terminal.run` attempt (the TUI relay):
    /// it may change the attempt's options, and a failure fails the attempt. An attempt that hc
    /// refused for want of a holder of its build ([is_holder_refusal]) is run once more after
    /// [Self::recover_refused_holder]; that refusal comes before hc creates anything.
    async fn open_with_beside<F, Fut>(
        &self,
        thread_id: &str,
        cwd: &str,
        (cols, rows): (u16, u16),
        mut options: OpenOptions,
        mut beside: F,
    ) -> Result<TerminalInfo, TerminalError>
    where
        F: FnMut(&mut OpenOptions) -> Result<Fut, TerminalError>,
        Fut: std::future::Future<Output = Result<(), TerminalError>>,
    {
        // Held until the terminal exists, so a restore or removal listing this folder's terminals
        // afterwards sees it (GOAT 1 #3690).
        let _folder = match self.open_guard.get() {
            Some(guard) => Some(guard(std::path::Path::new(cwd)).map_err(TerminalError::Cwd)?),
            None => None,
        };
        options.labels.extend([
            (LABEL_THREAD.to_owned(), thread_id.to_owned()),
            (LABEL_DATA.to_owned(), self.owner.data_label.to_string()),
        ]);
        let mut client = self.client().await?;
        let mut recovered = false;
        loop {
            let mut attempt = options.clone();
            let side = beside(&mut attempt)?;
            let result = tokio::try_join!(self.run_once(&client, cwd, (cols, rows), attempt), side);
            match result {
                Err(error)
                    if !recovered
                        && is_holder_refusal(&error)
                        && self.recover_refused_holder(&client).await? =>
                {
                    recovered = true;
                    client = self.client().await?;
                }
                result => return result.map(|(info, ())| info),
            }
        }
    }

    /// One `terminal.run` on `client`, then the attach.
    async fn run_once(
        &self,
        client: &HcClient,
        cwd: &str,
        (cols, rows): (u16, u16),
        options: OpenOptions,
    ) -> Result<TerminalInfo, TerminalError> {
        brain_holds()?;
        let mut env = options.env;
        if cfg!(unix) && std::env::var_os("HC_SOCKET").is_none_or(|set| set.is_empty()) {
            // The core got it from this host (see [super::hc_process]) and hands it to every shell. There it would
            // win over the HC_SESSION and folders of an `hc` or a development host. Empty counts as not set.
            env.entry("HC_SOCKET".into()).or_default();
        }
        let record = client
            .call(
                "terminal.run",
                json!({
                    "argv": options.argv,
                    "cwd": goat2_engine_api::verbatim::plain_path(std::path::Path::new(cwd)),
                    "labels": options.labels,
                    "env": env,
                    "size": {"cols": cols, "rows": rows},
                    "no_parent": true,
                }),
            )
            .await?;
        let info = self.owner.info(&record).ok_or_else(|| {
            TerminalError::Core(HcError::Protocol("terminal.run lost GOAT's labels".into()))
        })?;
        self.record_persisted_session(&info);
        // The terminal exists now. An attach that fails for a passing reason (the core still
        // spawning it) leaves it to the first subscribe; only a terminal that is no longer ours fails.
        match self.attach(&info.address, cols, rows).await {
            Err(e @ TerminalError::NotOwned(_)) => Err(e),
            Ok(_) | Err(_) => Ok(info),
        }
    }

    pub(super) fn tui_marker(&self, thread_id: &str) -> PathBuf {
        self.config
            .data_dir
            .join("threads")
            .join(thread_id)
            .join(".terminal-tui")
    }

    /// Remove the TUI fence marker under the thread store's write gate (review R1: a read-only
    /// store removes nothing). A marker already gone is fine; a refusal leaves it (the fence holds).
    pub(super) fn remove_tui_marker(&self, thread_id: &str) -> std::io::Result<()> {
        let marker = self.tui_marker(thread_id);
        let mut removed = Err(std::io::Error::other(
            "refused by the thread store's write gate",
        ));
        let mut remove = || {
            removed = match std::fs::remove_file(&marker) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        };
        match self.thread_gate.get() {
            Some(gate) => {
                gate(thread_id, &mut remove);
            }
            None => remove(),
        }
        removed
    }

    /// Serialized by the thread actor with engine admission. The marker survives a host restart
    /// and keeps admission fenced if hc's daemon is down while its holder still runs the CLI.
    pub async fn tui_holds(&self, thread_id: &str) -> Result<bool, TerminalError> {
        let marker = self.tui_marker(thread_id);
        if !tokio::fs::try_exists(&marker)
            .await
            .map_err(|_| TerminalError::Tui("check"))?
        {
            return Ok(false);
        }
        let client = self.client().await?;
        let result = client.call(
            "terminal.list",
            json!({"labels": {LABEL_THREAD: thread_id, LABEL_DATA: &*self.owner.data_label, LABEL_ROLE: TUI_ROLE}}),
        ).await?;
        let terminals = result["terminals"]
            .as_array()
            .ok_or(TerminalError::Tui("check"))?;
        if terminals.iter().any(|record| {
            tui_record(record)
                && record["state"].as_str() == Some("live")
                && self.owner.thread_of_labels(record.get("labels")).as_deref() == Some(thread_id)
        }) {
            return Ok(true);
        }
        self.remove_tui_marker(thread_id)
            .map_err(|_| TerminalError::Tui("release"))?;
        Ok(false)
    }

    /// Called only from the thread actor, after the idle engine has shut down.
    pub async fn open_tui(
        &self,
        thread_id: &str,
        cwd: &str,
        size: (u16, u16),
        launch: crate::engine::TerminalLaunch,
    ) -> Result<TerminalInfo, TerminalError> {
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (thread_id, cwd, size, launch);
            Err(TerminalError::Tui("start"))
        }
        #[cfg(any(unix, windows))]
        {
            use super::super::tui::{LAUNCH_FLAG, LAUNCH_SOCKET, Relay};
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
            let shown = serde_json::to_string(&launch.display_args)
                .map_err(|_| TerminalError::Tui("start"))?;
            self.client().await?;
            let options = OpenOptions {
                argv,
                labels: [
                    (LABEL_ROLE.to_owned(), TUI_ROLE.to_owned()),
                    (LABEL_TUI_ARGS.to_owned(), shown),
                ]
                .into(),
                env: BTreeMap::new(),
            };
            // Always establish the fence before asking hc to spawn. If delivery is uncertain,
            // the next admission confirms the terminal state with hc before releasing the fence.
            self.create_tui_marker(thread_id)
                .map_err(|_| TerminalError::Tui("reserve"))?;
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

    /// [`Self::open`] once per `client_request_id`: a repeat with the same arguments gets the first
    /// result (and `true`: deduped), with other arguments [`TerminalError::IdempotencyConflict`].
    /// `env` is set in the terminal's shell; it is not part of the request's identity (the host
    /// derives it, the client never sends it) and is never logged.
    // discipline-allow: suppression-reason moved unchanged from terminal/service.rs
    #[allow(clippy::too_many_arguments)]
    pub async fn open_once(
        &self,
        client_request_id: &str,
        thread_id: &str,
        cwd: &str,
        argv: Vec<String>,
        env: BTreeMap<String, String>,
        cols: u16,
        rows: u16,
    ) -> Result<(TerminalInfo, bool), TerminalError> {
        let args = serde_json::to_string(&json!([thread_id, cwd, argv, cols, rows]))
            .map_err(|e| HcError::Protocol(e.to_string()))?;
        let (cell, repeat) = self.request_cell(client_request_id, args)?;
        let result = cell
            .get_or_init(|| async {
                check_cwd(cwd).await?;
                self.open_with(
                    thread_id,
                    cwd,
                    (cols, rows),
                    OpenOptions {
                        argv,
                        env,
                        ..Default::default()
                    },
                )
                .await
            })
            .await
            .clone();
        result.map(|info| (info, repeat))
    }

    /// One cell per clientRequestId (open and restart share them): a repeat with the same arguments
    /// waits for the first and gets `true`, other arguments are a conflict; other requests run alongside.
    fn request_cell(
        &self,
        client_request_id: &str,
        args: String,
    ) -> Result<(OpenCell, bool), TerminalError> {
        let mut opens = self
            .opens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match opens.iter().find(|(k, _, _)| k == client_request_id) {
            Some((_, first_args, _)) if *first_args != args => {
                Err(TerminalError::IdempotencyConflict)
            }
            Some((_, _, cell)) => Ok((cell.clone(), true)),
            None => {
                if opens.len() >= 256 {
                    opens.pop_front();
                }
                let cell = Arc::new(tokio::sync::OnceCell::new());
                opens.push_back((client_request_id.to_string(), args, cell.clone()));
                Ok((cell, false))
            }
        }
    }

    /// [`Self::restart`] once per `client_request_id`, as [`Self::open_once`]. As there, the
    /// environment (`env_for`, from the terminal's thread) is not part of the request's identity.
    pub async fn restart_once(
        &self,
        client_request_id: &str,
        address: &str,
        cols: u16,
        rows: u16,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<(TerminalInfo, bool), TerminalError> {
        self.restart_once_in_cwd(client_request_id, address, cols, rows, None, env_for)
            .await
    }

    pub async fn restart_once_in_cwd(
        &self,
        client_request_id: &str,
        address: &str,
        cols: u16,
        rows: u16,
        cwd_override: Option<&str>,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<(TerminalInfo, bool), TerminalError> {
        let args = serde_json::to_string(&json!(["restart", address, cols, rows]))
            .map_err(|e| HcError::Protocol(e.to_string()))?;
        let (cell, repeat) = self.request_cell(client_request_id, args)?;
        let result = cell
            .get_or_init(|| self.restart_in_cwd(address, cols, rows, cwd_override, env_for))
            .await
            .clone();
        result.map(|info| (info, repeat))
    }

    /// v1 `terminal.restart` (Manager.ts:2794-2884 @ 916b5ccc1b2): checks the folder (v1
    /// assertValidCwd, :2803), ends the program of a terminal this host owns, live or ended, and starts
    /// it again in the same folder with the same arguments and labels at `cols`x`rows`, with empty
    /// history (v1 clears it, :2863). herdr-core cannot respawn a terminal in place and never reuses an
    /// address, so the old terminal is removed (as `close`) and the new one has a new address; views
    /// of the old one get its `killed` end. A session's terminal hand-off is refused: its CLI
    /// arguments went through a one-time relay. `env_for` gets the terminal's thread and returns
    /// the environment of the new run (the drawer's project variables, as `terminal_open` sets them).
    pub async fn restart(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<TerminalInfo, TerminalError> {
        self.restart_in_cwd(address, cols, rows, None, env_for)
            .await
    }

    async fn restart_in_cwd(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
        cwd_override: Option<&str>,
        env_for: impl FnOnce(&str) -> BTreeMap<String, String>,
    ) -> Result<TerminalInfo, TerminalError> {
        check_address(address)?;
        let client = self.client().await?;
        let record = client
            .call("terminal.get", json!({"terminal": address}))
            .await?;
        let info = match self.owner.info(&record) {
            Some(info) if info.address == address => info,
            _ => return Err(TerminalError::NotOwned(address.to_string())),
        };
        if tui_record(&record) {
            return Err(TerminalError::NotRestartable(address.to_string()));
        }
        let target_cwd = cwd_override.unwrap_or(&info.cwd);
        check_cwd(target_cwd).await?;
        brain_holds()?;
        self.close(address).await?;
        // Every label is copied, GOAT's own owner labels (thread, data folder) included on purpose:
        // the new terminal belongs to the same thread and GOAT, and open_with sets them again anyway.
        let labels = record["labels"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect();
        let options = OpenOptions {
            argv: info.argv,
            labels,
            env: env_for(&info.thread_id),
        };
        self.open_with(&info.thread_id, target_cwd, (cols, rows), options)
            .await
            .map_err(|e| TerminalError::RestartFailed(address.to_string(), Box::new(e)))
    }
}

/// v1 Manager.ts:1401-1413 (assertValidCwd): the folder must exist and be a directory, with v1's
/// messages (contracts terminal.ts:415-417, 426-428, 438-440). Symlinks are followed, like stat.
async fn check_cwd(cwd: &str) -> Result<(), TerminalError> {
    match tokio::fs::metadata(cwd).await {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(TerminalError::Cwd(format!(
            "Terminal cwd is not a directory: {cwd}"
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TerminalError::Cwd(format!(
            "Terminal folder does not exist: {cwd}. Restore the folder at this path before retrying."
        ))),
        Err(_) => Err(TerminalError::Cwd(format!(
            "Failed to access terminal cwd: {cwd}"
        ))),
    }
}
