//! Remote surface paths (owner directive 2026-12-09, remote host MCP parity Slice 2): the MCP paths an
//! agent reaches on another machine with `host` through [crate::rpc::PeerRpcBody::SurfaceRead] and
//! [crate::rpc::PeerRpcBody::SurfaceWrite]. Each path names the capability a peer advertises when it
//! serves it, so a caller tells an older peer apart and sends it nothing (`remote_outdated`), and
//! whether it reads one thread there or this machine's schedules.

use crate::peer::{
    MESH_CAP_REMOTE_DIFF, MESH_CAP_REMOTE_PULL_REQUESTS, MESH_CAP_REMOTE_REPO_MAP,
    MESH_CAP_REMOTE_SCHEDULE_RUN, MESH_CAP_REMOTE_SCHEDULES, MESH_CAP_REMOTE_SET_MODEL,
    MESH_CAP_REMOTE_WORKSPACES,
};

/// What a remote surface path reaches on the owning machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceScope {
    /// One thread there, named by `threadId`: its launcher, or any thread for a full peer.
    Thread,
    /// That machine's scheduled tasks: full peers only.
    Schedules,
}

/// One remote surface path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfacePath {
    pub path: &'static str,
    /// The capability a peer advertises when it serves this path.
    pub capability: &'static str,
    /// Travels as [crate::rpc::PeerRpcBody::SurfaceWrite] with the caller's runtime mode.
    pub write: bool,
    pub scope: SurfaceScope,
}

const fn read(path: &'static str, capability: &'static str, scope: SurfaceScope) -> SurfacePath {
    SurfacePath {
        path,
        capability,
        write: false,
        scope,
    }
}

const fn write(path: &'static str, capability: &'static str) -> SurfacePath {
    SurfacePath {
        path,
        capability,
        write: true,
        scope: SurfaceScope::Schedules,
    }
}

const fn write_thread(path: &'static str, capability: &'static str) -> SurfacePath {
    SurfacePath {
        path,
        capability,
        write: true,
        scope: SurfaceScope::Thread,
    }
}

/// Every remote surface path. `terminal.*` is not here: its handles are the calling thread's own
/// terminals (devlog 2026-12-09-symmetric-remote-host-mcp-parity-slice2.md).
pub const SURFACE_PATHS: &[SurfacePath] = &[
    read("thread.diff", MESH_CAP_REMOTE_DIFF, SurfaceScope::Thread),
    read(
        "thread.turn_diff",
        MESH_CAP_REMOTE_DIFF,
        SurfaceScope::Thread,
    ),
    read(
        "worktree.status",
        MESH_CAP_REMOTE_WORKSPACES,
        SurfaceScope::Thread,
    ),
    read(
        "workspace.list",
        MESH_CAP_REMOTE_WORKSPACES,
        SurfaceScope::Thread,
    ),
    read(
        "workspace.read",
        MESH_CAP_REMOTE_WORKSPACES,
        SurfaceScope::Thread,
    ),
    read(
        "workspace.search",
        MESH_CAP_REMOTE_WORKSPACES,
        SurfaceScope::Thread,
    ),
    read("repo.map", MESH_CAP_REMOTE_REPO_MAP, SurfaceScope::Thread),
    read(
        "pull_request.read",
        MESH_CAP_REMOTE_PULL_REQUESTS,
        SurfaceScope::Thread,
    ),
    read(
        "pull_request.checks",
        MESH_CAP_REMOTE_PULL_REQUESTS,
        SurfaceScope::Thread,
    ),
    read(
        "pull_request.activity",
        MESH_CAP_REMOTE_PULL_REQUESTS,
        SurfaceScope::Thread,
    ),
    read(
        "pull_request.list",
        MESH_CAP_REMOTE_PULL_REQUESTS,
        SurfaceScope::Thread,
    ),
    read(
        "schedule.list",
        MESH_CAP_REMOTE_SCHEDULES,
        SurfaceScope::Schedules,
    ),
    read(
        "schedule.delivery_list",
        MESH_CAP_REMOTE_SCHEDULES,
        SurfaceScope::Schedules,
    ),
    read(
        "scheduler.status",
        MESH_CAP_REMOTE_SCHEDULES,
        SurfaceScope::Schedules,
    ),
    write("schedule.create", MESH_CAP_REMOTE_SCHEDULES),
    write("schedule.update", MESH_CAP_REMOTE_SCHEDULES),
    write("schedule.delete", MESH_CAP_REMOTE_SCHEDULES),
    write("schedule.run", MESH_CAP_REMOTE_SCHEDULE_RUN),
    write_thread("thread.set_model", MESH_CAP_REMOTE_SET_MODEL),
];

/// The remote surface entry of `path`, if it has one.
pub fn surface_path(path: &str) -> Option<&'static SurfacePath> {
    SURFACE_PATHS.iter().find(|p| p.path == path)
}

/// The argument that names the machine on `path`: `machine` on `pull_request.list`, whose `host`
/// is the forge host of `scope: "search"`; `host` everywhere else.
pub fn machine_arg(path: &str) -> &'static str {
    if path == "pull_request.list" {
        "machine"
    } else {
        "host"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer::MESH_CAPABILITIES;

    #[test]
    fn every_surface_path_is_advertised_and_only_schedules_write() {
        for p in SURFACE_PATHS {
            assert!(MESH_CAPABILITIES.contains(&p.capability), "{}", p.path);
            assert_eq!(
                p.write,
                matches!(
                    p.path,
                    "schedule.create"
                        | "schedule.update"
                        | "schedule.delete"
                        | "schedule.run"
                        | "thread.set_model"
                ),
                "{}",
                p.path
            );
            assert_eq!(surface_path(p.path), Some(p));
        }
        assert!(surface_path("terminal.write").is_none());
        // A peer that serves the other schedule writes may not know this one yet.
        let run = surface_path("schedule.run").unwrap();
        assert_eq!(run.capability, crate::peer::MESH_CAP_REMOTE_SCHEDULE_RUN);
        assert_eq!(machine_arg("pull_request.list"), "machine");
        assert_eq!(machine_arg("pull_request.read"), "host");
    }
}
