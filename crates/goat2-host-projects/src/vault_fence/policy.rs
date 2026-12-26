//! The policy of one start.

use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::FenceStartError;
use goat2_sandbox::{FENCE_WRITABLE_DIRS, FenceInputs, FenceRefusal, VaultFencePolicy};

use super::homes::NotedHomes;
use super::reach::{Fixed, is_in, look_up, resolved};
use super::records::Records;
use super::tools::Tool;

/// Folders in a data folder that some session or other fenced start may write to, besides [FENCE_WRITABLE_DIRS]. One
/// start sees only its own part of them. [build] opens nothing else, so no other folder in a data folder ever holds
/// something an agent wrote, except the homes in [NotedHomes].
const PRIVATE_WRITABLE: &[&str] = &[THREADS, "checkpoints", MCP_CACHE, TRASH, PRIVATE_STARTS];
/// Where GOAT makes the homes of accounts. Each is written down before an agent may write to it.
const HOMES: &[&str] = &["provider-homes", "claude-home"];
pub(super) const THREADS: &str = "threads";
const MCP_CACHE: &str = "cache/mcp-lazy";
/// Removed worktrees. Git looks through one before it goes for good.
const TRASH: &str = "trash";
/// The folders of [goat2_engine_api::vault_fence::HostFence::private_folder].
pub(super) const PRIVATE_STARTS: &str = "cache/private-starts";
/// GOAT's own copies of repositories, each at `<host>/<owner>/<repository>` or deeper.
pub(super) const REPOSITORIES: &str = "repos";
const REPOSITORY_LEVEL: usize = 3;

/// The folders of a data folder in which some agent may write, except for homes.
pub(super) fn written_by_agents(data_dir: &Path) -> Vec<PathBuf> {
    // Agents cannot write to the last one themselves. A web page that an agent opened decides what lies there.
    let names = (FENCE_WRITABLE_DIRS.iter().chain(PRIVATE_WRITABLE)).chain(&["agent-downloads"]);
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
    /// The only one of [REPOSITORIES] that this start sees. None = all of them, for sessions, whose worktrees can belong to
    /// any.
    pub(super) repository: Option<PathBuf>,
    /// The same, only to read.
    pub(super) readable: Vec<PathBuf>,
    pub(super) workspaces: Vec<PathBuf>,
}

/// `programs` are the paths that must stay as they are because GOAT starts something from them without the fence, and
/// `account_settings` those that such a program reads in the home of a fenced account. Not all of these need to be there.
pub(super) fn build(
    records: &Records,
    ports: &[u16],
    programs: &[PathBuf],
    account_settings: &[PathBuf],
    places: &Places,
) -> Result<VaultFencePolicy, FenceStartError> {
    let mut read_only = records.install_paths()?;
    read_only.extend_from_slice(programs);
    let env = &records.env;
    let open = written_by_agents(records.data_dir());
    let mut session_dirs = places.writable.clone();
    session_dirs.extend(places.repository.clone());
    if let Some(folder) = (session_dirs.iter().chain(&places.thread_dir))
        .find(|folder| !open.iter().any(|open| folder.starts_with(open)))
    {
        return Err(FenceStartError::refused(
            "unsupported",
            format!("{folder:?} is not in a folder that agents may write to"),
        ));
    }
    session_dirs.extend_from_slice(places.homes.paths());
    let settings: Vec<PathBuf> = (Tool::ALL.into_iter())
        .flat_map(|tool| env.settings_of(tool))
        .chain(account_settings.iter().cloned())
        .chain(goat2_sandbox::system_tool_paths())
        .chain(env.read_only_places())
        .collect();
    let mut policy = VaultFencePolicy::for_host(&FenceInputs {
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
        extra_hidden_sockets: &env.host_folders_for_policy(),
        hidden_prefixes: &env.host_folder_names(),
        workspaces: &places.workspaces,
        zdotdir: env.zdotdir.as_deref(),
        settings_paths: &settings,
        tmux_tmpdir: env.tmux_tmpdir.as_deref(),
        display: env.display.as_deref(),
        wayland_display: env.wayland_display.as_deref(),
    })
    .map_err(refused)?;
    if places.repository.is_some() {
        let is_all = |dir: &PathBuf| {
            (records.data_dirs.iter()).any(|data| *dir == data.path.join(REPOSITORIES))
        };
        policy.visible_subdirs.retain(|dir| !is_all(dir));
    }
    Ok(policy)
}

/// `folder` as one of GOAT's own copies of repositories, below the data folder as it is given here. None when it lies
/// elsewhere. Refused when it lies among them and is none, or when a link leads to it: an agent that works in one of them
/// could have put the link there.
pub(super) fn managed_repository(
    data_dir: &Path,
    folder: &Path,
) -> Result<Option<PathBuf>, FenceStartError> {
    let all = data_dir.join(REPOSITORIES);
    let real = resolved(&all);
    if !folder.starts_with(&all) && !is_in(&resolved(folder), &real) {
        return Ok(None);
    }
    let rest = (folder.strip_prefix(&all)).or_else(|_| folder.strip_prefix(&real));
    let repository = rest.ok().filter(|rest| {
        let is_plain = |part| matches!(part, std::path::Component::Normal(_));
        rest.components().count() >= REPOSITORY_LEVEL
            && rest.components().all(is_plain)
            && look_up(folder)
                .is_ok_and(|found| found.real == real.join(rest) && found.real.is_dir())
    });
    match repository {
        Some(rest) => Ok(Some(all.join(rest))),
        None => Err(FenceStartError::refused(
            "unsupported",
            format!("{folder:?} is not one of GOAT's own repositories"),
        )),
    }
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
    // A startup file or setting that is there stays as it is too.
    let kept: Vec<PathBuf> = (policy.read_only_paths.iter())
        .chain(&policy.startup_paths)
        .cloned()
        .collect();
    let fixed = Fixed::new(&kept, &data, &open);
    // The fence on macOS refuses these names whether or not something is there.
    if cfg!(target_os = "macos") {
        fixed.with_free_names(&policy.startup_paths)
    } else {
        fixed
    }
}
