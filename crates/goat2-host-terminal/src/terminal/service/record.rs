//! herdr-core's terminal records as this host reads them: who owns one, what it runs, what may be shown.

use std::sync::Arc;

use serde_json::Value;

use super::super::tui::LAUNCH_FLAG;
use super::{LABEL_AGENT_OWNER, LABEL_DATA, LABEL_ROLE, LABEL_THREAD, LABEL_TUI_ARGS};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalInfo {
    /// herdr-core's address (`t7`), never reused by that core.
    pub address: String,
    pub thread_id: String,
    pub cwd: String,
    pub argv: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    pub live: bool,
    /// The window title the program set. Empty for a mirror: such a CLI can put its task there.
    pub title: String,
    /// Why the program ended or is pending (herdr-core `reason`), when it did.
    pub reason: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    /// The process the core started in the terminal, while it has one.
    pub pid: Option<u32>,
    /// What runs in the foreground now (`None` once the terminal finished).
    pub foreground: Option<TerminalForeground>,
    /// Agent opener identity (`goat2.agent_owner` label) when opened via MCP; `None` for person
    /// drawer and TUI terminals.
    pub agent_owner: Option<String>,
    /// True when this terminal is a session TUI hand-off (`goat2.role=tui`).
    pub is_tui: bool,
    /// True when a cloud agent's CLI is mirrored from this terminal (`goat2.role=mirror`). Its output is not redacted.
    pub is_mirror: bool,
}

/// What a terminal's programs do that its record does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalActivity {
    /// The TCP ports they listen on, lowest first. None when they are not known.
    pub ports: Option<Vec<u16>>,
    /// A program told the terminal how to start it again (OSC 7577). None when this host has not seen a word on it.
    pub resume_announced: Option<bool>,
}

/// The leader of a terminal's foreground process group. The core also reports its arguments. They are left out on
/// purpose: a relayed CLI got them through the relay because they can hold a task or a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalForeground {
    pub pid: u32,
    /// The process name as the OS has it (`node`, `vim`).
    pub name: String,
    pub cwd: String,
}

impl TerminalForeground {
    fn of(record: &Value) -> Option<Self> {
        let foreground = record.get("foreground")?;
        let text = |key: &str| {
            foreground
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Some(Self {
            pid: pid_of(foreground)?,
            name: text("name"),
            cwd: text("cwd"),
        })
    }
}

fn pid_of(record: &Value) -> Option<u32> {
    record
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0)
}

/// The roles whose program gets its arguments and environment through the one-use relay (`terminal/tui.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RelayedRole {
    Tui,
    Mirror,
}

impl RelayedRole {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Tui => "tui",
            Self::Mirror => "mirror",
        }
    }
}

fn has_role(record: &Value, role: RelayedRole) -> bool {
    record["labels"][LABEL_ROLE].as_str() == Some(role.label())
}

/// A session's TUI hand-off and nothing else: this decides whether a thread's engine stays fenced
/// ([super::TerminalService::tui_holds]) and whether its marker goes.
pub(super) fn tui_record(record: &Value) -> bool {
    has_role(record, RelayedRole::Tui)
}

/// Any terminal started through the relay. It cannot be started again from its record, because its arguments and
/// environment are gone, and the launcher in its argv is not what a person should see.
pub(super) fn relayed_record(record: &Value) -> bool {
    tui_record(record)
        || has_role(record, RelayedRole::Mirror)
        || record["argv"][1].as_str() == Some(LAUNCH_FLAG)
}

/// What owns a terminal: shared by the service and its tasks.
#[derive(Clone)]
pub(super) struct Owner {
    pub(super) data_label: Arc<str>,
}

impl Owner {
    pub(super) fn thread_of_labels(&self, labels: Option<&Value>) -> Option<String> {
        let labels = labels?;
        // A project's server is no terminal of a thread, whatever else its labels say.
        if super::server_ops::server_labels(Some(labels)) {
            return None;
        }
        if labels.get(LABEL_DATA).and_then(Value::as_str) != Some(&*self.data_label) {
            return None;
        }
        labels
            .get(LABEL_THREAD)
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    }

    pub(super) fn info(&self, record: &Value) -> Option<TerminalInfo> {
        let thread_id = self.thread_of_labels(record.get("labels"))?;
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
        let int_of = |k: &str| {
            record
                .get(k)
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok())
        };
        let is_mirror = has_role(record, RelayedRole::Mirror);
        let agent_owner = record
            .get("labels")
            .and_then(|labels| labels.get(LABEL_AGENT_OWNER))
            .and_then(Value::as_str)
            .filter(|owner| !owner.is_empty())
            .map(str::to_owned);
        Some(TerminalInfo {
            address: str_of("address"),
            thread_id,
            cwd: str_of("cwd"),
            argv: shown_argv(record),
            cols: u16_of("cols"),
            rows: u16_of("rows"),
            live: record.get("state").and_then(Value::as_str) == Some("live"),
            title: if is_mirror {
                String::new()
            } else {
                str_of("title")
            },
            reason: record
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_string),
            exit_code: int_of("exit_code"),
            signal: int_of("signal"),
            pid: pid_of(record),
            foreground: TerminalForeground::of(record),
            agent_owner,
            is_tui: tui_record(record),
            is_mirror,
        })
    }
}

fn shown_argv(record: &Value) -> Vec<String> {
    let mut argv: Vec<String> = record
        .get("argv")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|arg| arg.as_str().map(str::to_owned))
        .collect();
    if relayed_record(record) && argv.get(1).is_some_and(|arg| arg == LAUNCH_FLAG) {
        // [launcher, --terminal-tui, program]: show the program and, for a TUI, its display arguments.
        argv.drain(..2);
        argv.truncate(1);
        if tui_record(record) {
            argv.extend(
                record["labels"][LABEL_TUI_ARGS]
                    .as_str()
                    .and_then(|args| serde_json::from_str::<Vec<String>>(args).ok())
                    .unwrap_or_default(),
            );
        }
    }
    argv
}
