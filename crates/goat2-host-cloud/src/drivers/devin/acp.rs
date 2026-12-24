//! One connection to Devin's program, which relays it to Devin's cloud. The program is offered no files and no terminal, and every
//! request it sends is refused, so it reaches nothing on this machine.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use async_trait::async_trait;
use goat2_engine_acp::flavor::{AcpFlavor, LaunchCommand};
use goat2_engine_acp::process::{ChildProcess, Launch};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_api::private_fs::create_private_dir_all;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::Instant;

use crate::drivers::{DriverCall, DriverError};

/// The longest message read. A page of sessions is well below it.
const MAX_LINE: usize = 16 * 1024 * 1024;
const NOT_FOUND: i64 = -32601;
/// Updates that describe a session and say nothing about its work.
const QUIET: [&str; 4] = [
    "available_commands_update",
    "config_option_update",
    "current_mode_update",
    "session_info_update",
];

/// Why a request has no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    /// Devin answered with an error.
    Said { code: i64, message: String },
    /// The connection ended or the time was up. Devin may have acted on the request.
    Lost,
}

impl Failure {
    /// For a request that changes nothing or that cannot have started work.
    pub(super) fn harmless(self) -> DriverError {
        match self {
            Self::Said { message, .. } => DriverError::Refused(message),
            Self::Lost => DriverError::Refused("Devin did not answer in time.".into()),
        }
    }

    pub(super) fn unconfirmed(self) -> DriverError {
        match self {
            Self::Said { message, .. } => DriverError::Unconfirmed(message),
            Self::Lost => DriverError::Unconfirmed("Devin did not answer in time.".into()),
        }
    }
}

type Answer = Result<Value, Failure>;

/// The program and the empty folder it runs in. Both end with the connection.
pub(super) struct Program {
    _child: ChildProcess,
    _folder: EmptyFolder,
}

struct EmptyFolder(PathBuf);

impl EmptyFolder {
    fn create() -> std::io::Result<Self> {
        let name = format!("goat2-devin-cloud-{}", uuid::Uuid::new_v4());
        let path = std::env::temp_dir().join(name);
        create_private_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for EmptyFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) struct Acp {
    input: Box<dyn AsyncBufRead + Send + Unpin>,
    output: Box<dyn AsyncWrite + Send + Unpin>,
    line: Vec<u8>,
    last_id: u64,
    answers: HashMap<u64, Answer>,
    /// Sessions that reported work on this connection.
    heard: HashSet<String>,
    closed: bool,
    _program: Option<Program>,
}

impl Acp {
    pub(super) fn new(
        input: impl tokio::io::AsyncRead + Send + Unpin + 'static,
        output: impl AsyncWrite + Send + Unpin + 'static,
        program: Option<Program>,
    ) -> Self {
        Self {
            input: Box::new(BufReader::with_capacity(64 * 1024, input)),
            output: Box::new(output),
            line: Vec::new(),
            last_id: 0,
            answers: HashMap::new(),
            heard: HashSet::new(),
            closed: false,
            _program: program,
        }
    }

    pub(super) async fn initialize(&mut self, until: Instant) -> Result<(), DriverError> {
        let command = LaunchCommand::new("devin", Vec::<String>::new());
        let version = RegistryAgentFlavor::new("devin", command, false).offered_protocol_version();
        let params = json!({
            "protocolVersion": version,
            "clientInfo": { "name": "goat", "title": "GOAT", "version": env!("CARGO_PKG_VERSION") },
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
        });
        let answer = self.call("initialize", params, until).await;
        let answer = answer.map_err(Failure::harmless)?;
        if answer["protocolVersion"] != json!(version) {
            return Err(DriverError::Refused(
                "This version of Devin's program speaks a protocol GOAT does not know.".into(),
            ));
        }
        Ok(())
    }

    async fn write(&mut self, message: &Value) -> Result<(), Failure> {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        let written = async {
            self.output.write_all(&line).await?;
            self.output.flush().await
        };
        written.await.map_err(|_| Failure::Lost)
    }

    /// Sends a request and does not wait for its answer.
    pub(super) async fn send(&mut self, method: &str, params: Value) -> Result<u64, Failure> {
        self.last_id += 1;
        let id = self.last_id;
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.write(&message).await?;
        Ok(id)
    }

    /// The answer to a request. None when it has not come until then.
    pub(super) async fn answer(&mut self, id: u64, until: Instant) -> Option<Answer> {
        loop {
            if let Some(answer) = self.answers.remove(&id) {
                return Some(answer);
            }
            if self.closed {
                return Some(Err(Failure::Lost));
            }
            tokio::time::timeout_at(until, self.read_one()).await.ok()?;
        }
    }

    pub(super) async fn call(&mut self, method: &str, params: Value, until: Instant) -> Answer {
        let sent = tokio::time::timeout_at(until, self.send(method, params)).await;
        let id = sent.map_err(|_| Failure::Lost)??;
        self.answer(id, until).await.unwrap_or(Err(Failure::Lost))
    }

    pub(super) fn heard(&self, session: &str) -> bool {
        self.heard.contains(session)
    }

    /// Reads one message. A read that is cut off by a time limit goes on where it stopped.
    async fn read_one(&mut self) {
        loop {
            let part = match self.input.fill_buf().await {
                Ok(part) if !part.is_empty() => part,
                _ => {
                    self.closed = true;
                    return;
                }
            };
            let end = part.iter().position(|byte| *byte == b'\n');
            let taken = end.map_or(part.len(), |at| at + 1);
            self.line.extend_from_slice(&part[..taken]);
            self.input.consume(taken);
            if self.line.len() > MAX_LINE {
                self.closed = true;
                return;
            }
            if end.is_some() {
                break;
            }
        }
        let line = std::mem::take(&mut self.line);
        if let Ok(message) = serde_json::from_slice(&line) {
            self.take(message).await;
        }
    }

    async fn take(&mut self, mut message: Value) {
        let id = message.get("id").filter(|id| !id.is_null()).cloned();
        if message.get("method").is_some() {
            if let Some(id) = id {
                let refusal = json!({ "code": NOT_FOUND, "message": "GOAT does not offer this." });
                let answer = json!({ "jsonrpc": "2.0", "id": id, "error": refusal });
                self.closed |= self.write(&answer).await.is_err();
            } else if message["method"] == "session/update" {
                let kind = message["params"]["update"]["sessionUpdate"].as_str();
                let session = message["params"]["sessionId"].as_str();
                if let (Some(kind), Some(session)) = (kind, session)
                    && !QUIET.contains(&kind)
                {
                    self.heard.insert(session.to_owned());
                }
            }
            return;
        }
        let Some(id) = id.and_then(|id| id.as_u64()) else {
            return;
        };
        let answer = match message.get("error") {
            Some(error) => Err(Failure::Said {
                code: error["code"].as_i64().unwrap_or_default(),
                message: error["message"].as_str().unwrap_or_default().to_owned(),
            }),
            None => Ok(message["result"].take()),
        };
        self.answers.insert(id, answer);
    }
}

/// How the driver reaches Devin. Tests put a scripted Devin here.
#[async_trait]
pub(super) trait Connect: Send + Sync {
    async fn open(&self, call: &DriverCall<'_>) -> Result<Acp, DriverError>;
    /// Whether the account's limits count dollars. Enterprise accounts count ACUs.
    async fn counts_dollars(&self, call: &DriverCall<'_>) -> Result<bool, DriverError>;
}

/// The account's own program.
pub(super) struct Cli;

impl Cli {
    /// The account's program with the arguments that make it Devin's cloud relay, or another of its commands.
    async fn launch(call: &DriverCall<'_>, command: &[&str]) -> Result<Launch, DriverError> {
        let agent = call.agent_command().await?;
        let program = (agent.binary)
            .ok_or_else(|| DriverError::Refused("This account has no Devin program.".into()))?;
        let mut launch = Launch::new(program)
            .without_host_identity()
            .without_unrelated_provider_credentials(&[]);
        let own = agent.args.into_iter().filter(|arg| arg != "acp");
        launch.args = (own.map(Into::into))
            .chain(command.iter().map(Into::into))
            .collect();
        let variables = call.target.launch.iter().flat_map(|launch| &launch.env);
        launch.env_set = variables
            .map(|(name, value)| (name.into(), value.into()))
            .collect();
        Ok(launch)
    }
}

fn not_started() -> DriverError {
    DriverError::Refused("Devin's program could not be started.".into())
}

#[async_trait]
impl Connect for Cli {
    async fn open(&self, call: &DriverCall<'_>) -> Result<Acp, DriverError> {
        let mut launch =
            Self::launch(call, &["acp", "--cloud", "--process-model=in-process"]).await?;
        let folder = EmptyFolder::create().map_err(|_| not_started())?;
        launch.cwd = Some(folder.0.clone());
        let mut child = ChildProcess::spawn(&launch).map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "Devin's program could not be started");
            not_started()
        })?;
        let (Some(input), Some(output)) = (child.take_stdout(), child.take_stdin()) else {
            return Err(not_started());
        };
        let program = Program {
            _child: child,
            _folder: folder,
        };
        let mut acp = Acp::new(input, output, Some(program));
        acp.initialize(call.deadline).await?;
        Ok(acp)
    }

    async fn counts_dollars(&self, call: &DriverCall<'_>) -> Result<bool, DriverError> {
        let launch = Self::launch(call, &["auth", "status"]).await?;
        let args: Vec<String> = (launch.args.iter())
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let environment = launch.child_environment().into_iter().collect();
        let ran = goat2_engine_acp::probe::support::spawn_and_collect(
            &launch.program,
            &args,
            &environment,
            None,
            call.left(),
        );
        let status = ran.await.ok().flatten().ok_or_else(not_started)?;
        Ok(says_self_serve(&status.stdout))
    }
}

/// The status of an account lists "Enterprise: no". Anything else is not known to count dollars.
pub(super) fn says_self_serve(status: &str) -> bool {
    status.lines().any(|line| {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case("enterprise") && value.trim().eq_ignore_ascii_case("no")
    })
}
