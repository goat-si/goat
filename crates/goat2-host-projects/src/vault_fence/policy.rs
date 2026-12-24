//! The policy of one start.

use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::FenceStartError;
use goat2_sandbox::{FENCE_WRITABLE_DIRS, FenceInputs, FenceRefusal, VaultFencePolicy};

use super::homes::NotedHomes;
use super::reach::Fixed;
use super::records::Records;

/// Folders in a data folder that some session or other fenced start may write to, besides [FENCE_WRITABLE_DIRS]. One
/// start sees only its own part of them. [build] opens nothing else, so no other folder in a data folder ever holds
/// something an agent wrote, except the homes in [NotedHomes].
const PRIVATE_WRITABLE: &[&str] = &[THREADS, "checkpoints", MCP_CACHE];
/// Where GOAT makes the homes of accounts. Each is written down before an agent may write to it.
const HOMES: &[&str] = &["provider-homes", "claude-home"];
pub(super) const THREADS: &str = "threads";
const MCP_CACHE: &str = "cache/mcp-lazy";

/// The folders of a data folder in which some agent may write, except for homes.
pub(super) fn written_by_agents(data_dir: &Path) -> Vec<PathBuf> {
    let names = FENCE_WRITABLE_DIRS.iter().chain(PRIVATE_WRITABLE);
    names.map(|name| data_dir.join(name)).collect()
}

/// The same and the folders for homes. No program in them counts as safe from agents.
pub(super) fn open_folders(data_dir: &Path) -> Vec<PathBuf> {
    let homes = HOMES.iter().map(|name| data_dir.join(name));
    written_by_agents(data_dir)
        .into_iter()
        .chain(homes)
        .collect()
}

/// The folder in which the on-demand MCP servers of one fenced session keep their lists and events. It is made before
/// the session and removed after it. None when the thread's id cannot name a folder.
pub fn mcp_cache_folder(data_dir: &Path, thread: &str) -> Option<PathBuf> {
    folder_name(thread).then(|| data_dir.join(MCP_CACHE).join(thread))
}

pub(super) fn folder_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(std::path::Component::Normal(part)) if part == name)
        && parts.next().is_none()
}

/// The folders one start works with, besides those every agent has.
#[derive(Debug, Default)]
pub(super) struct Places {
    pub(super) thread_dir: Option<PathBuf>,
    /// In a data folder, for this start alone.
    pub(super) writable: Vec<PathBuf>,
    /// The homes of its account in the data folder. It may write to them too.
    pub(super) homes: NotedHomes,
    /// The same, only to read.
    pub(super) readable: Vec<PathBuf>,
    pub(super) workspaces: Vec<PathBuf>,
}

/// `programs` are the paths that must stay as they are because GOAT starts something from them without the fence.
pub(super) fn build(
    records: &Records,
    ports: &[u16],
    programs: &[PathBuf],
    places: &Places,
) -> Result<VaultFencePolicy, FenceStartError> {
    let mut read_only = records.install_paths()?;
    read_only.extend_from_slice(programs);
    let env = &records.env;
    let open = written_by_agents(records.data_dir());
    let mut session_dirs = places.writable.clone();
    if let Some(folder) = (session_dirs.iter().chain(&places.thread_dir))
        .find(|folder| !open.iter().any(|open| folder.starts_with(open)))
    {
        return Err(FenceStartError::refused(
            "unsupported",
            format!("{folder:?} is not in a folder that agents may write to"),
        ));
    }
    session_dirs.extend_from_slice(places.homes.paths());
    VaultFencePolicy::for_host(&FenceInputs {
        data_dirs: &records.data_dirs,
        install_paths: &read_only,
        host_program: &records.host_program,
        terminal_folders: &records.terminal_folders(),
        home: env.home.as_deref(),
        runtime_dir: env.runtime_dir.as_deref(),
        state_home: env.state_home.as_deref(),
        session_bus_address: env.session_bus_address.as_deref(),
        host_ports: ports,
        thread_dir: places.thread_dir.as_deref(),
        session_dirs: &session_dirs,
        session_read_only_dirs: &places.readable,
        extra_hidden_sockets: &[],
        workspaces: &places.workspaces,
        zdotdir: env.zdotdir.as_deref(),
        tmux_tmpdir: env.tmux_tmpdir.as_deref(),
        display: env.display.as_deref(),
        wayland_display: env.wayland_display.as_deref(),
    })
    .map_err(refused)
}

fn refused(refusal: FenceRefusal) -> FenceStartError {
    FenceStartError::refused(refusal.reason.code(), refusal.detail)
}

pub(super) fn to_bytes(policy: &VaultFencePolicy) -> Result<Vec<u8>, FenceStartError> {
    serde_json::to_vec(policy)
        .map_err(|err| FenceStartError::refused("unsupported", err.to_string()))
}

/// What a program behind `policy` cannot change. In `opened` are homes that other agents could write to.
pub(super) fn fixed(policy: &VaultFencePolicy, opened: &[PathBuf]) -> Fixed {
    let data: Vec<PathBuf> = policy
        .data_dirs
        .iter()
        .map(|dir| dir.path.clone())
        .collect();
    let mut open: Vec<PathBuf> = data.iter().flat_map(|dir| open_folders(dir)).collect();
    open.extend_from_slice(&policy.visible_subdirs);
    open.extend_from_slice(opened);
    Fixed::new(&policy.read_only_paths, &data, &open)
}
