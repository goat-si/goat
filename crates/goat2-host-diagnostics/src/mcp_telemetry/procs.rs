//! The process side of MCP telemetry: one bounded process-table read, parsed in memory, the fixed
//! executable categories, and matching a process against a configured launch.
//!
//! Command lines are read here only to compare them with the launch the host configured itself
//! (the stray scanner does the same). They never leave this module: [ProcessSample] has no
//! `Serialize`, its `Debug` masks the command, and matching compares keyed digests.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::strays::{parse_lstart_then_rest, split_ws_token};

/// The `ps -o` format this module parses.
pub const MCP_PS_FORMAT: &str = "pid=,ppid=,pgid=,sess=,rss=,lstart=,command=";

/// At most this many process rows are parsed; more mark the table partial.
pub const MAX_PROCESS_ROWS: usize = 100_000;

/// Executables that run a script named by their next argument (a shebang launch such as
/// `npx` runs as `node /path/npx ...`).
const INTERPRETERS: &[&str] = &[
    "node", "nodejs", "bun", "deno", "python", "python3", "uv", "uvx", "ruby", "perl", "sh",
    "bash", "env",
];

/// The basename of the GOAT ACP MCP bridge, the built-in goat server's only stdio process.
const ACP_BRIDGE_BASENAME: &str = "goat2-acp-mcp-bridge";
/// The bridge's on-demand proxy for an opted-in stdio server (PERF-P0-09; the host writes it as
/// `goat2_host_gateway::mcp_servers::lazy::LAZY_STDIO_SUBCOMMAND`).
const LAZY_STDIO_MARKER: &str = " lazy-stdio ";

/// One process-table row. The command line is kept for in-memory matching only.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessSample {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    /// The `ps` session token (Linux: the session id; macOS: an opaque value). Compared only.
    pub(crate) session: String,
    pub rss_bytes: u64,
    pub started_at_ms: i64,
    command: String,
}

impl ProcessSample {
    /// A row from its fields (tests and callers that read the table another way).
    pub fn new(
        pid: u32,
        ppid: u32,
        pgid: u32,
        session: &str,
        rss_bytes: u64,
        started_at_ms: i64,
        command: &str,
    ) -> Self {
        Self {
            pid,
            ppid,
            pgid,
            session: session.to_owned(),
            rss_bytes,
            started_at_ms,
            command: command.to_owned(),
        }
    }

    pub(crate) fn command(&self) -> &str {
        &self.command
    }
}

impl fmt::Debug for ProcessSample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessSample")
            .field("pid", &self.pid)
            .field("ppid", &self.ppid)
            .field("pgid", &self.pgid)
            .field("rss_bytes", &self.rss_bytes)
            .field("started_at_ms", &self.started_at_ms)
            .field("command", &"<redacted>")
            .finish()
    }
}

/// How complete a process-table read was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessTableStatus {
    Ok,
    /// The output or the row count hit its cap: some processes are missing.
    Partial,
    /// This platform has no `ps` to read.
    Unsupported,
    Error,
}

/// One process-table read.
#[derive(Debug, Clone)]
pub struct ProcessTable {
    pub(crate) rows: Vec<ProcessSample>,
    pub(crate) status: ProcessTableStatus,
    /// Fixed text (plus an I/O error or exit status) when the read failed; never process output.
    pub(crate) error: Option<String>,
}

impl ProcessTable {
    pub fn from_rows(rows: Vec<ProcessSample>, status: ProcessTableStatus) -> Self {
        Self {
            rows,
            status,
            error: None,
        }
    }

    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            rows: Vec::new(),
            status: ProcessTableStatus::Error,
            error: Some(error.into()),
        }
    }

    pub fn unsupported() -> Self {
        Self {
            rows: Vec::new(),
            status: ProcessTableStatus::Unsupported,
            error: None,
        }
    }

    pub fn status(&self) -> ProcessTableStatus {
        self.status
    }

    /// True when a child of `parent` matches this launch: proof a spawned test server has exec'd,
    /// not just forked (a forked child still shows the parent's command). Tests wait on it before
    /// reading the table under test.
    #[cfg(any(test, feature = "test-support"))]
    pub fn has_child_with_launch(&self, parent: u32, command: &str, args: &[String]) -> bool {
        let key = [7u8; 32];
        let launch = LaunchDigest::new(&key, command, args);
        self.rows
            .iter()
            .any(|r| r.ppid == parent && launch.matches(&key, r.command()))
    }
}

/// Parses `LC_ALL=C TZ=UTC ps -axww -o` [MCP_PS_FORMAT] output; the flag is true when more than
/// [MAX_PROCESS_ROWS] rows were present.
pub fn parse_ps_samples(stdout: &str) -> (Vec<ProcessSample>, bool) {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        if let Some(row) = parse_line(line) {
            if rows.len() == MAX_PROCESS_ROWS {
                return (rows, true);
            }
            rows.push(row);
        }
    }
    (rows, false)
}

fn parse_line(line: &str) -> Option<ProcessSample> {
    let rest = line.trim_start();
    let (pid, rest) = split_ws_token(rest)?;
    let (ppid, rest) = split_ws_token(rest.trim_start())?;
    let (pgid, rest) = split_ws_token(rest.trim_start())?;
    let (session, rest) = split_ws_token(rest.trim_start())?;
    let (rss, rest) = split_ws_token(rest.trim_start())?;
    let (started_at_ms, command) = parse_lstart_then_rest(rest.trim_start())?;
    let rss_kib: u64 = rss.parse().ok()?;
    Some(ProcessSample {
        pid: pid.parse().ok()?,
        ppid: ppid.parse().ok()?,
        pgid: pgid.parse().ok()?,
        session: session.to_owned(),
        rss_bytes: rss_kib.saturating_mul(1024),
        started_at_ms,
        command: command.trim_end().to_owned(),
    })
}

/// Reads this machine's process table once (bounded by the `ps` runner's timeout and output cap).
pub fn read_process_table() -> ProcessTable {
    #[cfg(unix)]
    {
        match crate::strays::run_ps(MCP_PS_FORMAT) {
            Ok(output) => {
                let (rows, capped) = parse_ps_samples(&output.stdout);
                let status = if output.truncated || capped {
                    ProcessTableStatus::Partial
                } else {
                    ProcessTableStatus::Ok
                };
                ProcessTable::from_rows(rows, status)
            }
            Err(error) => ProcessTable::failed(error),
        }
    }
    #[cfg(not(unix))]
    {
        ProcessTable::unsupported()
    }
}

/// The fixed category an engine child is reported under. Only these literals leave the host: never
/// a command line, an argument or an executable name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildCategory {
    Node,
    Python,
    Uv,
    Docker,
    Shell,
    CodexHelper,
    Goat,
    Other,
}

/// What the host learned from a child's executable, compared in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExeKind {
    pub category: ChildCategory,
    /// The executable is GOAT's ACP MCP bridge (the built-in goat server's stdio process).
    pub acp_bridge: bool,
}

impl ExeKind {
    pub const OTHER: Self = Self {
        category: ChildCategory::Other,
        acp_bridge: false,
    };
}

/// Classifies an executable basename into a fixed category.
pub fn exe_kind_for_basename(basename: &str) -> ExeKind {
    let category = match basename {
        ACP_BRIDGE_BASENAME => {
            return ExeKind {
                category: ChildCategory::Goat,
                acp_bridge: true,
            };
        }
        "node" | "nodejs" => ChildCategory::Node,
        "uv" | "uvx" => ChildCategory::Uv,
        "docker" | "podman" => ChildCategory::Docker,
        "sh" | "bash" | "zsh" | "dash" | "fish" => ChildCategory::Shell,
        b if b.starts_with("python") => ChildCategory::Python,
        b if b.starts_with("codex") => ChildCategory::CodexHelper,
        b if b.starts_with("goat2-") => ChildCategory::Goat,
        _ => ChildCategory::Other,
    };
    ExeKind {
        category,
        acp_bridge: false,
    }
}

/// Classifies a live process by the basename of its executable file (Linux `/proc/<pid>/exe`,
/// macOS `proc_pidpath`); [ExeKind::OTHER] when it cannot be read.
pub fn system_exe_kind(pid: u32) -> ExeKind {
    match exe_path(pid) {
        Some(path) => path
            .rsplit('/')
            .next()
            .map(exe_kind_for_basename)
            .unwrap_or(ExeKind::OTHER),
        None => ExeKind::OTHER,
    }
}

#[cfg(target_os = "linux")]
fn exe_path(pid: u32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(target_os = "macos")]
fn exe_path(pid: u32) -> Option<String> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut buf = vec![0u8; 4 * 1024];
    let size = u32::try_from(buf.len()).ok()?;
    // SAFETY: the buffer is valid for `size` bytes; proc_pidpath writes at most that many and
    // returns the length written (or <= 0 on error).
    let written = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), size) };
    let written = usize::try_from(written).ok().filter(|&n| n > 0)?;
    buf.truncate(written);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn exe_path(_pid: u32) -> Option<String> {
    None
}

/// SHA-256 over a per-process key and the value: what telemetry keeps instead of launch strings.
pub(crate) fn keyed_digest(key: &[u8; 32], value: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(key);
    hasher.update([0u8]);
    hasher.update(value);
    hasher.finalize().into()
}

/// A configured stdio launch reduced to keyed digests: the command's basename, and the joined
/// argument text with its length when there are arguments.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct LaunchDigest {
    command: [u8; 32],
    tail: Option<(usize, [u8; 32])>,
}

impl LaunchDigest {
    pub(crate) fn new(key: &[u8; 32], command: &str, args: &[String]) -> Self {
        let command = keyed_digest(key, basename(command).as_bytes());
        let tail = (!args.is_empty()).then(|| {
            let joined = args.join(" ");
            (joined.len(), keyed_digest(key, joined.as_bytes()))
        });
        Self { command, tail }
    }

    /// True when the process command line starts with this launch's executable (or an interpreter
    /// running a script of that name) and then holds exactly its argument text.
    pub(crate) fn matches(&self, key: &[u8; 32], command: &str) -> bool {
        let command = command.trim();
        let Some(identity_end) = self.identity_end(key, command) else {
            return false;
        };
        let rest = &command[identity_end..];
        match self.tail {
            None => rest.trim().is_empty(),
            Some((len, digest)) => {
                let bytes = rest.as_bytes();
                // The tail sits after at least one space that follows the identity.
                if bytes.len() < len + 1 {
                    return false;
                }
                let start = bytes.len() - len;
                bytes[start - 1] == b' ' && keyed_digest(key, &bytes[start..]) == digest
            }
        }
    }

    fn identity_end(&self, key: &[u8; 32], command: &str) -> Option<usize> {
        let (first, after_first) = split_ws_token(command)?;
        if keyed_digest(key, basename(first).as_bytes()) == self.command {
            return Some(first.len());
        }
        if !INTERPRETERS.contains(&basename(first)) {
            return None;
        }
        let skipped = after_first.len() - after_first.trim_start().len();
        let (second, _) = split_ws_token(after_first.trim_start())?;
        (keyed_digest(key, basename(second).as_bytes()) == self.command)
            .then_some(first.len() + skipped + second.len())
    }
}

fn basename(token: &str) -> &str {
    token.rsplit('/').next().unwrap_or(token)
}

/// For a process whose executable is the ACP MCP bridge: when it is an on-demand proxy
/// (`<bridge> lazy-stdio [flags] -- <command> <args>`), the texts that may be the server launch it
/// runs, one after each ` -- ` (a flag value such as the cache path may hold one too; only a text
/// that equals a configured launch counts); None for the built-in goat server's bridge. The marker
/// is searched, not taken from a fixed token, because the bridge's path may hold spaces (an app
/// bundle).
pub(crate) fn lazy_stdio_launches(command: &str) -> Option<Vec<&str>> {
    let at = command.find(LAZY_STDIO_MARKER)?;
    let rest = &command[at + LAZY_STDIO_MARKER.len() - 1..];
    Some(
        rest.match_indices(" -- ")
            .map(|(i, sep)| &rest[i + sep.len()..])
            .collect(),
    )
}
