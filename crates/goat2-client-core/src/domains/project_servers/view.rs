//! One server as a phone shows it.

use goat2_contracts::ProjectServerAction;
use serde::{Deserialize, Serialize};

use super::{ProjectServersAccess, ProjectServersError, read};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectServerStatusView {
    Starting,
    Running,
    Stopped,
    Crashed,
    /// A status of a newer computer.
    #[serde(other)]
    Unknown,
}

impl ProjectServerStatusView {
    const fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    const fn tone(self) -> ProjectServerTone {
        match self {
            Self::Starting => ProjectServerTone::Busy,
            Self::Running => ProjectServerTone::Live,
            Self::Crashed => ProjectServerTone::Failed,
            Self::Stopped | Self::Unknown => ProjectServerTone::Quiet,
        }
    }
}

/// How loud a server is. The apps give each tone its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectServerTone {
    Live,
    Busy,
    Quiet,
    Failed,
}

/// The fields of the contract's `ProjectServer` that a phone shows. The status is open here, so one server of a newer computer does not
/// hide the others.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Server {
    server_id: String,
    name: String,
    url: String,
    status: ProjectServerStatusView,
    command: String,
    cwd: String,
    keep_running: bool,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    exit_reason: Option<String>,
    #[serde(default)]
    rss_bytes: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct Reply {
    servers: Vec<Server>,
}

/// A step in its fixed place. One that is not available stays there and is dimmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectServerActionView {
    pub action: ProjectServerAction,
    pub available: bool,
    /// What the person has to agree to first: `removes` or `stops_and_removes`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectServerView {
    pub id: String,
    pub name: String,
    /// The address on the computer itself. A phone copies it and never opens it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Host and port of `url`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub status: ProjectServerStatusView,
    pub tone: ProjectServerTone,
    /// Why it ended, when the person did not end it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    pub command: String,
    pub cwd: String,
    pub keep_running: bool,
    pub can_keep: bool,
    pub actions: Vec<ProjectServerActionView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectServersView {
    pub servers: Vec<ProjectServerView>,
    /// How many are starting or running.
    pub active: usize,
    pub can_stop_all: bool,
    pub read_only: bool,
}

/// The servers of a `projectServers` answer, in the computer's order.
pub fn project_servers(
    reply_json: &str,
    access: ProjectServersAccess,
) -> Result<ProjectServersView, ProjectServersError> {
    let reply: Reply = read("the reply", reply_json).map_err(ProjectServersError::InvalidReply)?;
    let active = (reply.servers.iter())
        .filter(|server| server.status.is_active())
        .count();
    Ok(ProjectServersView {
        servers: (reply.servers.into_iter())
            .map(|server| show(server, access))
            .collect(),
        active,
        can_stop_all: access.can_operate && active > 0,
        read_only: !access.can_operate,
    })
}

fn show(server: Server, access: ProjectServersAccess) -> ProjectServerView {
    let status = server.status;
    let active = status.is_active();
    let address = loopback_address(&server.url);
    ProjectServerView {
        id: server.server_id,
        name: server.name,
        url: address.is_some().then_some(server.url),
        address,
        status,
        tone: status.tone(),
        reason: (server.exit_reason.as_deref())
            .filter(|_| !active)
            .and_then(reason),
        exit_code: server.exit_code.filter(|_| !active),
        memory_mib: (server.rss_bytes)
            .filter(|_| active)
            .map(|bytes| bytes / (1024 * 1024)),
        command: server.command,
        cwd: server.cwd,
        keep_running: server.keep_running,
        can_keep: access.can_operate && access.can_write_settings,
        actions: actions(status, server.keep_running, access),
    }
}

fn actions(
    status: ProjectServerStatusView,
    keep_running: bool,
    access: ProjectServersAccess,
) -> Vec<ProjectServerActionView> {
    let active = status.is_active();
    let ended = matches!(
        status,
        ProjectServerStatusView::Stopped | ProjectServerStatusView::Crashed
    );
    [
        // The idle time does not count for a server that is kept running.
        (ProjectServerAction::Open, active && !keep_running, None),
        (ProjectServerAction::Restart, active || ended, None),
        (ProjectServerAction::Stop, active, None),
        (
            ProjectServerAction::Remove,
            true,
            Some(if ended {
                "removes"
            } else {
                "stops_and_removes"
            }),
        ),
    ]
    .into_iter()
    .map(|(action, fits, confirm)| ProjectServerActionView {
        action,
        available: fits && access.can_operate,
        confirm,
    })
    .collect()
}

/// The codes of the host that a person has words for. A stop by a person needs none.
fn reason(code: &str) -> Option<&'static str> {
    const KNOWN: [&str; 8] = [
        "exited",
        "idle_timeout",
        "loopback_unverified",
        "loopback_violation",
        "memory_limit_exceeded",
        "signaled",
        "start_failed",
        "terminal_lost",
    ];
    if code == "stopped" {
        return None;
    }
    Some((KNOWN.into_iter().find(|known| *known == code)).unwrap_or("other"))
}

/// Host and port of an address on the computer itself. Nothing for any other address.
pub(super) fn loopback_address(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let is_loopback = match url.host()? {
        url::Host::Domain(name) => name == "localhost",
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    let plain = url.username().is_empty() && url.password().is_none();
    if !(url.scheme() == "http" && is_loopback && plain) {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}
