//! The terminals of project servers. They belong to a project and carry no goat2.thread label, so nothing that works on a
//! thread's terminals (list, close, the sweep for orphans, the agents' terminal tools) finds them.
//!
//! herdr-core ends what still belongs to the terminal's session. A program that left it keeps running, so
//! [TerminalService::server_end] looks for the rest itself. It signals only processes it can prove: those that carry the
//! server's own id in their environment, or that were seen below the terminal and still have the same start time.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::client::HcError;
use super::super::ports;
use super::hc_process::is_holder_refusal;
use super::open::check_cwd;
use super::{LABEL_DATA, LABEL_ROLE, LABEL_THREAD, TerminalError, TerminalService, brain_holds};

pub use super::super::ports::{Programs, SeenProcess};

pub const LABEL_SERVER_ID: &str = "goat2.server_id";
pub const LABEL_PROJECT: &str = "goat2.project";
pub const LABEL_CREATOR_THREAD: &str = "goat2.creator_thread";
pub const ROLE_PROJECT_SERVER: &str = "project_server";
/// Set for every server. Whatever it starts inherits it.
pub const SERVER_ID_ENV: &str = "GOAT_SERVER_ID";

const COLS: u16 = 120;
const ROWS: u16 = 40;
/// The lines asked for when the end of the output is read.
const TAIL_LINES: u64 = 5_000;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// How long what outlived the terminal may take to end before it is killed.
const TERM_WAIT: Duration = Duration::from_secs(2);
const KILL_WAIT: Duration = Duration::from_secs(2);

/// A terminal of a project server, whoever asks. It never counts as a thread's terminal.
pub(super) fn server_record(record: &Value) -> bool {
    server_labels(record.get("labels"))
}

pub(super) fn server_labels(labels: Option<&Value>) -> bool {
    labels
        .and_then(|labels| labels.get(LABEL_ROLE))
        .and_then(Value::as_str)
        == Some(ROLE_PROJECT_SERVER)
}

#[derive(Debug)]
pub struct ServerLaunch<'a> {
    pub server_id: &'a str,
    pub project_id: &'a str,
    pub creator_thread: Option<&'a str>,
    pub cwd: &'a str,
    pub argv: Vec<String>,
    /// [SERVER_ID_ENV] is added.
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerTerminal {
    pub address: String,
    pub server_id: String,
    pub live: bool,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
}

/// How a server ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerEnd {
    /// The end of its output, unredacted. None when it could not be read.
    pub tail: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
}

impl TerminalService {
    fn server_of(&self, record: &Value) -> Option<ServerTerminal> {
        let labels = record.get("labels")?;
        let text = |value: &Value| value.as_str().map(str::to_owned);
        if !server_record(record)
            || labels.get(LABEL_DATA).and_then(Value::as_str) != Some(&*self.owner.data_label)
            || labels.get(LABEL_THREAD).is_some()
        {
            return None;
        }
        let number = |key: &str| record[key].as_i64().and_then(|n| i32::try_from(n).ok());
        Some(ServerTerminal {
            address: text(&record["address"])?,
            server_id: text(&labels[LABEL_SERVER_ID])?,
            live: record["state"].as_str() == Some("live"),
            pid: record["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
                .filter(|pid| *pid > 1),
            exit_code: number("exit_code"),
            signal: number("signal"),
        })
    }

    /// Starts a server's program. Nobody is attached to it.
    pub async fn server_open(
        &self,
        launch: ServerLaunch<'_>,
    ) -> Result<ServerTerminal, TerminalError> {
        check_cwd(launch.cwd).await?;
        let _folder = match self.open_guard.get() {
            Some(guard) => Some(guard(Path::new(launch.cwd)).map_err(TerminalError::Cwd)?),
            None => None,
        };
        let mut labels = BTreeMap::from([
            (LABEL_DATA, &*self.owner.data_label),
            (LABEL_ROLE, ROLE_PROJECT_SERVER),
            (LABEL_SERVER_ID, launch.server_id),
            (LABEL_PROJECT, launch.project_id),
        ]);
        labels.extend(
            launch
                .creator_thread
                .map(|thread| (LABEL_CREATOR_THREAD, thread)),
        );
        let mut env = launch.env;
        env.insert(SERVER_ID_ENV.to_owned(), launch.server_id.to_owned());
        // As for every terminal: the core's own socket stays out of its programs.
        env.entry("HC_SOCKET".to_owned()).or_default();
        let request = json!({
            "argv": launch.argv,
            "cwd": goat2_engine_api::verbatim::plain_path(Path::new(launch.cwd)),
            "labels": labels,
            "env": env,
            "size": {"cols": COLS, "rows": ROWS},
            "no_parent": true,
        });
        let mut client = self.client().await?;
        let mut recovered = false;
        let record = loop {
            brain_holds()?;
            match client.call("terminal.run", request.clone()).await {
                Ok(record) => break record,
                Err(error) => {
                    let error = TerminalError::from(error);
                    // The core refuses this before it starts anything.
                    if recovered
                        || !is_holder_refusal(&error)
                        || !self.recover_refused_holder(&client).await?
                    {
                        return Err(error);
                    }
                    recovered = true;
                    client = self.client().await?;
                }
            }
        };
        self.server_of(&record).ok_or_else(|| {
            HcError::Protocol("terminal.run lost the labels of the server".into()).into()
        })
    }

    /// The terminals of all of this host's servers, ended ones too. None when no core runs. Starts none.
    pub async fn server_terminals(&self) -> Result<Option<Vec<ServerTerminal>>, TerminalError> {
        let Some(client) = self.try_existing_client().await? else {
            return Ok(None);
        };
        let filter = json!({"all": true, "labels": {LABEL_DATA: &*self.owner.data_label, LABEL_ROLE: ROLE_PROJECT_SERVER}});
        let reply = client.call("terminal.list", filter).await?;
        let list = reply["terminals"]
            .as_array()
            .ok_or_else(|| HcError::Protocol("terminal.list without its terminals".into()))?;
        Ok(Some(
            list.iter()
                .filter_map(|record| self.server_of(record))
                .collect(),
        ))
    }

    /// Whether a process of the server runs, also when herdr-core does not.
    pub async fn server_has_process(&self, server_id: &str) -> bool {
        let marker = server_id.to_owned();
        let marked = tokio::task::spawn_blocking(move || ports::marked(&marker)).await;
        // Not known counts as running, so that nothing is ended for it.
        marked.map_or(true, |all| all.iter().any(SeenProcess::is_running))
    }

    /// The processes, memory and listening addresses of live servers, by server id. One that is not known is missing.
    pub async fn server_programs(&self, servers: &[ServerTerminal]) -> HashMap<String, Programs> {
        let roots: Vec<ports::Root> = (servers.iter().filter(|server| server.live))
            .filter_map(|server| {
                Some(ports::Root {
                    pid: server.pid?,
                    marker: Some(server.server_id.clone()),
                })
            })
            .collect();
        let mut found = ports::listening_with_addr(roots).await;
        servers
            .iter()
            .filter_map(|server| Some((server.server_id.clone(), found.remove(&server.pid?)?)))
            .collect()
    }

    /// The end of a server's output, unredacted.
    pub async fn server_tail(
        &self,
        address: &str,
        max_bytes: usize,
    ) -> Result<String, TerminalError> {
        let client = self.client().await?;
        self.server_get(&client, address).await?;
        read_tail(&client, address, max_bytes).await
    }

    async fn server_get(
        &self,
        client: &super::HcClient,
        address: &str,
    ) -> Result<ServerTerminal, TerminalError> {
        super::check_address(address)?;
        let record = client
            .call("terminal.get", json!({"terminal": address}))
            .await?;
        (self
            .server_of(&record)
            .filter(|server| server.address == address))
        .ok_or_else(|| TerminalError::NotOwned(address.to_owned()))
    }

    /// Ends a server with all its processes, reads the end of its output and removes the terminal. seen are the processes
    /// that were below it before. An error means that something may still run, and the terminal may still be there.
    /// server_id's processes end also without a terminal, for one that herdr-core does not know any more.
    pub async fn server_end(
        &self,
        server_id: &str,
        terminal: Option<&ServerTerminal>,
        seen: &HashSet<SeenProcess>,
        tail_bytes: usize,
    ) -> Result<ServerEnd, TerminalError> {
        let mut seen = seen.clone();
        let known = match terminal {
            Some(terminal) => match self.try_existing_client().await? {
                Some(client) => match self.server_get(&client, &terminal.address).await {
                    Ok(now) => Some((client, now)),
                    Err(error) if is_gone(&error) => None,
                    Err(error) => return Err(error),
                },
                None => None,
            },
            None => None,
        };
        let Some((client, mut now)) = known else {
            end_processes(server_id, &seen).await?;
            return Ok(ServerEnd::default());
        };
        if now.live {
            let programs = self.server_programs(std::slice::from_ref(&now)).await;
            seen.extend((programs.into_values()).flat_map(|programs| programs.processes));
            brain_holds()?;
            match client
                .call("terminal.kill", json!({"terminal": now.address}))
                .await
            {
                Ok(_) => {}
                Err(HcError::Rpc { kind, .. }) if kind == "not_found" => {}
                Err(error) => return Err(error.into()),
            }
            if let Ok(ended) = self.server_get(&client, &now.address).await {
                now = ended;
            }
        }
        end_processes(server_id, &seen).await?;
        // The output goes with the terminal, so it is read first.
        let tail = read_tail(&client, &now.address, tail_bytes).await.ok();
        match client
            .call("terminal.rm", json!({"terminal": now.address}))
            .await
        {
            Ok(_) => {}
            Err(HcError::Rpc { kind, .. }) if kind == "not_found" => {}
            Err(error) => return Err(error.into()),
        }
        Ok(ServerEnd {
            tail,
            exit_code: now.exit_code,
            signal: now.signal,
        })
    }
}

fn is_gone(error: &TerminalError) -> bool {
    matches!(error, TerminalError::Core(HcError::Rpc { kind, .. }) if kind == "not_found")
}

async fn read_tail(
    client: &super::HcClient,
    address: &str,
    max_bytes: usize,
) -> Result<String, TerminalError> {
    let request = json!({"terminal": address, "lines": TAIL_LINES});
    let reply = client
        .call_within("terminal.read", request, READ_TIMEOUT)
        .await?;
    let text = reply["text"]
        .as_str()
        .ok_or_else(|| HcError::Protocol("terminal.read did not return the output".into()))?;
    let mut start = text.len().saturating_sub(max_bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    Ok(text[start..].to_owned())
}

/// Ends what is left of a server. Never its terminal's first process by number alone: that id may be somebody else's by now.
async fn end_processes(server_id: &str, seen: &HashSet<SeenProcess>) -> Result<(), TerminalError> {
    const MARKER_RESCAN_INTERVAL: Duration = Duration::from_millis(250);
    const INITIAL_POLL: Duration = Duration::from_millis(25);
    const MAX_POLL: Duration = Duration::from_millis(100);

    let scan_marked = async || {
        let marker = server_id.to_owned();
        let marked = tokio::task::spawn_blocking(move || ports::marked(&marker)).await;
        let mut found = marked.unwrap_or_default();
        found.retain(SeenProcess::is_running);
        found
    };

    let mut tracked: HashSet<SeenProcess> = seen.clone();
    for (kill, wait) in [(false, TERM_WAIT), (true, KILL_WAIT)] {
        let until = tokio::time::Instant::now() + wait;
        let mut told = HashSet::new();
        let mut last_scan: Option<tokio::time::Instant> = None;
        let mut poll_delay = INITIAL_POLL;
        loop {
            let now = tokio::time::Instant::now();
            let need_scan = last_scan
                .is_none_or(|at| now.saturating_duration_since(at) >= MARKER_RESCAN_INTERVAL);
            if need_scan {
                tracked.extend(scan_marked().await);
                last_scan = Some(tokio::time::Instant::now());
            }
            tracked.retain(SeenProcess::is_running);
            if tracked.is_empty() {
                // Confirm with one final marker scan before declaring all descendants gone so a
                // child spawned since the previous scan is never missed.
                if !need_scan {
                    tracked.extend(scan_marked().await);
                    tracked.retain(SeenProcess::is_running);
                }
                if tracked.is_empty() {
                    return Ok(());
                }
            }
            // Also one that was started since the last look.
            for process in tracked.iter().copied() {
                if told.insert(process) {
                    signal(&process, kill);
                }
            }
            if tokio::time::Instant::now() >= until {
                break;
            }
            tokio::time::sleep(poll_delay).await;
            poll_delay = (poll_delay * 2).min(MAX_POLL);
        }
    }
    Err(HcError::Unavailable("processes of the server are still running".into()).into())
}

#[cfg(unix)]
fn signal(process: &SeenProcess, kill: bool) {
    let Ok(pid) = libc::pid_t::try_from(process.pid) else {
        return;
    };
    let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
    // The descriptor stays with this process, also when its id goes to another one after the look.
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
        // SAFETY: opens a descriptor for a process and gives -1 when there is none.
        let opened = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if let Some(fd) = i32::try_from(opened).ok().filter(|fd| *fd >= 0) {
            // SAFETY: a new descriptor that nobody else owns.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            if process.is_running() {
                let none = std::ptr::null::<libc::siginfo_t>();
                // SAFETY: signals the process of this descriptor. An error means that it ended.
                unsafe {
                    libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, none, 0)
                };
            }
            return;
        }
    }
    // Looked at again right before, because an id can be given to another process.
    if pid > 1 && process.is_running() {
        // SAFETY: signals one process that was just checked. An error means that it ended.
        unsafe { libc::kill(pid, signal) };
    }
}

#[cfg(not(unix))]
fn signal(_: &SeenProcess, _: bool) {}
