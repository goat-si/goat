//! The host's terminals: open, list, attach, write, resize and close herdr-core terminals for threads.
//!
//! Ownership (owner rule 2026-11-29): GOAT lists, attaches and closes only terminals labelled
//! `goat2.data=<this host's data dir>` and `goat2.thread=<thread id>`. A terminal without them (a
//! person's own `hc` terminals, GOAT v1's) or with another data dir is never touched.
//!
//! Performance: one herdr-core attach per terminal however many UI views watch it, one reader task per
//! attach (no timers), output appended to one bounded buffer and fanned out by a broadcast channel; a
//! subscriber that falls behind re-reads from the buffer by position instead of growing a queue.
//! Credit goes back to the core only after output is in the buffer, so the core bounds what is in flight.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use super::client::{HcClient, HcError, StreamEvent};
use super::frame;
use super::history::{
    BoundedHistory, DEFAULT_HISTORY_BYTE_LIMIT, DEFAULT_HISTORY_LINE_LIMIT, HistoryRead,
};
use super::paths;

pub const LABEL_THREAD: &str = "goat2.thread";
pub const LABEL_DATA: &str = "goat2.data";

/// Return credit to the core once this much output is buffered.
const CREDIT_BATCH: usize = 64 << 10;
/// Scrollback lines the core paints first when the host attaches (the drawer's restored history).
const ATTACH_HISTORY_LINES: u64 = 5_000;
const LIVE_EVENTS: usize = 256;

#[derive(Debug, Clone)]
pub struct TerminalConfig {
    /// This host's data dir; its display form is the `goat2.data` label.
    pub data_dir: PathBuf,
    /// herdr-core's client socket.
    pub socket: PathBuf,
    /// The `hc` program that starts a stopped core; `None` = never start one.
    pub hc_program: Option<PathBuf>,
    pub history_lines: usize,
    pub history_bytes: usize,
}

impl TerminalConfig {
    /// herdr-core's rules for the socket, GOAT 2's for the program (bundled first, then PATH).
    pub fn from_env(data_dir: PathBuf) -> Self {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        #[cfg(unix)]
        let uid = unsafe { libc::getuid() };
        #[cfg(not(unix))]
        let uid = 0;
        let exe = std::env::current_exe().ok();
        Self {
            data_dir,
            socket: paths::core_socket(&paths::ProcessEnv, &home, uid),
            hc_program: paths::hc_program(&paths::ProcessEnv, exe.as_deref()),
            history_lines: DEFAULT_HISTORY_LINE_LIMIT,
            history_bytes: DEFAULT_HISTORY_BYTE_LIMIT,
        }
    }
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum TerminalError {
    #[error("terminal {0} does not belong to this GOAT")]
    NotOwned(String),
    #[error("terminal {0} is not attached")]
    NotAttached(String),
    #[error(transparent)]
    Core(#[from] HcError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalInfo {
    /// herdr-core's address (`t7`).
    pub address: String,
    pub thread_id: String,
    pub cwd: String,
    pub argv: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    pub live: bool,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    /// Output bytes at positions `start..end` of the terminal's buffer.
    Output {
        start: u64,
        end: u64,
        data: Arc<Vec<u8>>,
    },
    Resized {
        cols: u16,
        rows: u16,
    },
    /// The attach ended: the core's reason (`exited`, `killed`, ...) or `core_disconnected`.
    Exited {
        reason: Value,
    },
}

pub struct Subscription {
    pub replay: HistoryRead,
    /// Set when the attach already ended.
    pub exited: Option<Value>,
    /// Live events after `replay`. On `Lagged`, continue with [`TerminalService::read`] from your position.
    pub events: broadcast::Receiver<TerminalEvent>,
}

struct AttachedState {
    history: BoundedHistory,
    exited: Option<Value>,
    size: (u16, u16),
}

struct Attached {
    channel: u32,
    client: HcClient,
    state: Mutex<AttachedState>,
    events: broadcast::Sender<TerminalEvent>,
}

pub struct TerminalService {
    config: TerminalConfig,
    data_label: String,
    connection: tokio::sync::Mutex<Option<HcClient>>,
    attached: Arc<Mutex<HashMap<String, Arc<Attached>>>>,
    attaching: tokio::sync::Mutex<()>,
}

impl TerminalService {
    pub fn new(config: TerminalConfig) -> Self {
        let data_label = config.data_dir.display().to_string();
        Self {
            config,
            data_label,
            connection: tokio::sync::Mutex::new(None),
            attached: Arc::default(),
            attaching: tokio::sync::Mutex::new(()),
        }
    }

    async fn client(&self) -> Result<HcClient, HcError> {
        let mut connection = self.connection.lock().await;
        if let Some(client) = connection.as_ref().filter(|c| !c.is_closed()) {
            return Ok(client.clone());
        }
        let client = match HcClient::connect(&self.config.socket).await {
            Ok((client, _)) => client,
            Err(HcError::Unavailable(first)) => {
                let Some(program) = &self.config.hc_program else {
                    return Err(HcError::Unavailable(format!(
                        "{first}; no hc program to start it"
                    )));
                };
                start_core(program).await?;
                HcClient::connect(&self.config.socket).await?.0
            }
            Err(e) => return Err(e),
        };
        *connection = Some(client.clone());
        Ok(client)
    }

    /// The thread this host owns the terminal for, if it does.
    fn owner(&self, record: &Value) -> Option<String> {
        let labels = record.get("labels")?;
        if labels.get(LABEL_DATA).and_then(Value::as_str) != Some(self.data_label.as_str()) {
            return None;
        }
        labels
            .get(LABEL_THREAD)
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    }

    fn info(&self, record: &Value) -> Option<TerminalInfo> {
        let thread_id = self.owner(record)?;
        let str_of = |k: &str| {
            record
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let u16_of = |k: &str| {
            record
                .get(k)
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(u16::MAX.into()) as u16
        };
        Some(TerminalInfo {
            address: str_of("address"),
            thread_id,
            cwd: str_of("cwd"),
            argv: record
                .get("argv")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            cols: u16_of("cols"),
            rows: u16_of("rows"),
            live: record.get("state").and_then(Value::as_str) == Some("live"),
            title: str_of("title"),
        })
    }

    async fn owned_record(
        &self,
        client: &HcClient,
        address: &str,
    ) -> Result<TerminalInfo, TerminalError> {
        let record = client
            .call("terminal.get", json!({"terminal": address}))
            .await?;
        self.info(&record)
            .ok_or_else(|| TerminalError::NotOwned(address.to_string()))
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
        let client = self.client().await?;
        let record = client
            .call(
                "terminal.run",
                json!({
                    "argv": argv,
                    "cwd": cwd,
                    "labels": {LABEL_THREAD: thread_id, LABEL_DATA: self.data_label},
                    "size": {"cols": cols, "rows": rows},
                    "no_parent": true,
                }),
            )
            .await?;
        let info = self.info(&record).ok_or_else(|| {
            TerminalError::Core(HcError::Protocol("terminal.run lost GOAT's labels".into()))
        })?;
        self.attach(&info.address, cols, rows).await?;
        Ok(info)
    }

    /// This host's terminals for a thread, live and finished.
    pub async fn list(&self, thread_id: &str) -> Result<Vec<TerminalInfo>, TerminalError> {
        let client = self.client().await?;
        let result = client
            .call(
                "terminal.list",
                json!({"all": true, "labels": {LABEL_THREAD: thread_id, LABEL_DATA: self.data_label}}),
            )
            .await?;
        // The core filters by labels; check again so a core that does not still never hands out others.
        Ok(result
            .get("terminals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| self.info(r))
            .filter(|t| t.thread_id == thread_id)
            .collect())
    }

    async fn attach(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Arc<Attached>, TerminalError> {
        if let Some(found) = self.live_attached(address) {
            return Ok(found);
        }
        let _one_at_a_time = self.attaching.lock().await;
        if let Some(found) = self.live_attached(address) {
            return Ok(found);
        }
        let client = self.client().await?;
        self.owned_record(&client, address).await?;
        let reply = client
            .call(
                "terminal.attach",
                json!({"terminal": address, "cols": cols, "rows": rows, "history": ATTACH_HISTORY_LINES}),
            )
            .await?;
        let channel = reply
            .get("channel")
            .and_then(Value::as_u64)
            .and_then(|c| u32::try_from(c).ok())
            .ok_or_else(|| HcError::Protocol(format!("attach reply without a channel: {reply}")))?;
        let stream = client.open_stream(channel);
        let attached = Arc::new(Attached {
            channel,
            client,
            state: Mutex::new(AttachedState {
                history: BoundedHistory::new(self.config.history_lines, self.config.history_bytes),
                exited: None,
                size: (cols, rows),
            }),
            events: broadcast::channel(LIVE_EVENTS).0,
        });
        self.attached
            .lock()
            .expect("attached")
            .insert(address.to_string(), attached.clone());
        tokio::spawn(pump(
            address.to_string(),
            attached.clone(),
            stream,
            self.attached.clone(),
        ));
        Ok(attached)
    }

    fn live_attached(&self, address: &str) -> Option<Arc<Attached>> {
        self.attached
            .lock()
            .expect("attached")
            .get(address)
            .filter(|a| !a.client.is_closed())
            .cloned()
    }

    /// Attaches if needed, then the buffered output from `from` (the retained start when `None`, up to
    /// `max_bytes`) and the live events after it, taken together so nothing is missed or repeated.
    pub async fn subscribe(
        &self,
        address: &str,
        from: Option<u64>,
        max_bytes: usize,
        cols: u16,
        rows: u16,
    ) -> Result<Subscription, TerminalError> {
        let attached = self.attach(address, cols, rows).await?;
        let state = attached.state.lock().expect("terminal state");
        Ok(Subscription {
            replay: state.history.read(from, max_bytes, state.exited.is_some()),
            exited: state.exited.clone(),
            events: attached.events.subscribe(),
        })
    }

    /// More buffered output from a position (after a lagged subscription, or a large replay).
    pub fn read(
        &self,
        address: &str,
        from: Option<u64>,
        max_bytes: usize,
    ) -> Result<HistoryRead, TerminalError> {
        let attached = self.attached_or_err(address)?;
        let state = attached.state.lock().expect("terminal state");
        Ok(state.history.read(from, max_bytes, state.exited.is_some()))
    }

    fn attached_or_err(&self, address: &str) -> Result<Arc<Attached>, TerminalError> {
        self.attached
            .lock()
            .expect("attached")
            .get(address)
            .cloned()
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))
    }

    /// Keys or pasted text (terminal-encoded bytes) for an attached terminal.
    pub fn write(&self, address: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        let attached = self.attached_or_err(address)?;
        attached.client.send_input(attached.channel, bytes)?;
        Ok(())
    }

    pub fn resize(&self, address: &str, cols: u16, rows: u16) -> Result<(), TerminalError> {
        let attached = self.attached_or_err(address)?;
        {
            let mut state = attached.state.lock().expect("terminal state");
            if state.size == (cols, rows) {
                return Ok(());
            }
            state.size = (cols, rows);
        }
        attached.client.send_frame(
            attached.channel,
            frame::RESIZE,
            &frame::resize_payload(cols, rows),
        )?;
        Ok(())
    }

    /// Ends a terminal this host owns; any other is refused before anything is sent.
    pub async fn close(&self, address: &str) -> Result<(), TerminalError> {
        let client = self.client().await?;
        let info = self.owned_record(&client, address).await?;
        if info.live {
            client
                .call("terminal.kill", json!({"terminal": address}))
                .await?;
        }
        Ok(())
    }

    /// Ends every live terminal of a thread (the thread was deleted).
    pub async fn close_thread(&self, thread_id: &str) -> Result<(), TerminalError> {
        for terminal in self.list(thread_id).await? {
            if terminal.live {
                self.close(&terminal.address).await?;
            }
        }
        Ok(())
    }
}

async fn pump(
    address: String,
    attached: Arc<Attached>,
    mut stream: mpsc::UnboundedReceiver<StreamEvent>,
    registry: Arc<Mutex<HashMap<String, Arc<Attached>>>>,
) {
    let mut credit = 0usize;
    while let Some(event) = stream.recv().await {
        match event {
            StreamEvent::Data(bytes) => {
                let n = bytes.len();
                {
                    let mut state = attached.state.lock().expect("terminal state");
                    let start = state.history.position();
                    state.history.append(&bytes);
                    let end = state.history.position();
                    let _ = attached.events.send(TerminalEvent::Output {
                        start,
                        end,
                        data: Arc::new(bytes),
                    });
                }
                credit += n;
                if credit >= CREDIT_BATCH {
                    let _ = attached.client.send_frame(
                        attached.channel,
                        frame::CREDIT,
                        &u32::try_from(credit).unwrap_or(u32::MAX).to_le_bytes(),
                    );
                    credit = 0;
                }
            }
            StreamEvent::Resize { cols, rows } => {
                attached.state.lock().expect("terminal state").size = (cols, rows);
                let _ = attached.events.send(TerminalEvent::Resized { cols, rows });
            }
            StreamEvent::Closed(reason) => {
                {
                    let mut state = attached.state.lock().expect("terminal state");
                    state.exited = Some(reason.clone());
                    let _ = attached.events.send(TerminalEvent::Exited { reason });
                }
                let mut registry = registry.lock().expect("attached");
                if registry
                    .get(&address)
                    .is_some_and(|a| Arc::ptr_eq(a, &attached))
                {
                    registry.remove(&address);
                }
                return;
            }
        }
    }
}

/// Starts this machine's core with `hc server start` (it loads the login environment itself).
async fn start_core(program: &std::path::Path) -> Result<(), HcError> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(["server", "start"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(20), command.output())
        .await
        .map_err(|_| {
            HcError::Unavailable(format!(
                "{} server start did not finish in 20 s",
                program.display()
            ))
        })?
        .map_err(|e| HcError::Unavailable(format!("{}: {e}", program.display())))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(HcError::Unavailable(format!(
            "{} server start failed ({}): {}",
            program.display(),
            output.status,
            stderr.trim()
        )));
    }
    Ok(())
}
