//! What this host found and made when the fence was turned on: its data folders, the folders of the terminal socket and
//! its installation.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

use goat2_engine_api::vault_fence::FenceStartError;
use goat2_sandbox::FenceDataDir;

use super::tools::Tool;

/// The names of GOAT's data folders in the home folder, one for each release channel.
const DATA_FOLDERS: &[&str] = &[".goat2", ".goat2-dev", ".goat2-release"];
/// Programs of this host that people and services start through a link.
const LAUNCHER_LINKS: &[&str] = &["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"];

/// What this host's own environment says about places. Agents have no say in it.
#[derive(Debug, Clone, Default)]
pub struct HostEnv {
    pub home: Option<PathBuf>,
    /// `XDG_RUNTIME_DIR`, or `/run/user/<uid>` on Linux when that is not set. It may not exist before sign-in.
    pub runtime_dir: Option<PathBuf>,
    pub state_home: Option<PathBuf>,
    pub config_home: Option<PathBuf>,
    pub session_bus_address: Option<String>,
    pub zdotdir: Option<PathBuf>,
    pub tmux_tmpdir: Option<PathBuf>,
    pub display: Option<String>,
    pub wayland_display: Option<String>,
    /// `HC_SOCKET`, a terminal socket set by hand.
    pub terminal_socket: Option<PathBuf>,
    /// The AppImage file this host runs from.
    pub app_image: Option<PathBuf>,
    pub aws_config_file: Option<PathBuf>,
    /// `AWS_SHARED_CREDENTIALS_FILE`.
    pub aws_credentials_file: Option<PathBuf>,
    pub op_config_dir: Option<PathBuf>,
    /// A fenced agent can make a file at a protected name that is free. The fence on Linux covers only what exists.
    pub missing_names_stay_open: bool,
    /// Asks for the folders of GOAT's helpers outside the data folder. The whole process shares that list, so a test that is
    /// not about them leaves this out.
    pub host_folders: Option<HostFolders>,
}

impl HostEnv {
    pub(super) fn of_this_process() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let path = |name: &str| var(name).map(PathBuf::from);
        let text = |name: &str| var(name).map(|value| value.to_string_lossy().into_owned());
        Self {
            home: goat2_engine_api::home::home_dir(),
            runtime_dir: path("XDG_RUNTIME_DIR").or_else(system_runtime_dir),
            state_home: path("XDG_STATE_HOME"),
            config_home: path("XDG_CONFIG_HOME"),
            session_bus_address: text("DBUS_SESSION_BUS_ADDRESS"),
            zdotdir: path("ZDOTDIR"),
            tmux_tmpdir: path("TMUX_TMPDIR"),
            display: text("DISPLAY"),
            wayland_display: text("WAYLAND_DISPLAY"),
            terminal_socket: path("HC_SOCKET"),
            app_image: path("APPIMAGE"),
            aws_config_file: path("AWS_CONFIG_FILE"),
            aws_credentials_file: path("AWS_SHARED_CREDENTIALS_FILE"),
            op_config_dir: path("OP_CONFIG_DIR"),
            missing_names_stay_open: !cfg!(target_os = "macos"),
            host_folders: Some(HostFolders::OF_THIS_PROCESS),
        }
    }

    pub(super) fn open_host_folders(&self) -> Vec<PathBuf> {
        self.host_folders
            .map(|all| (all.open)())
            .unwrap_or_default()
    }

    /// The same, as many as a policy takes.
    pub(super) fn host_folders_for_policy(&self) -> Vec<PathBuf> {
        self.host_folders
            .map(|all| (all.for_policy)())
            .unwrap_or_default()
    }

    pub(super) fn knows_all_host_folders(&self) -> bool {
        self.host_folders.is_none_or(|all| (all.knows_all)())
    }

    /// How the paths of all such folders begin, also of those that earlier hosts left or later ones make.
    pub(super) fn host_folder_names(&self) -> Vec<PathBuf> {
        self.host_folders
            .map(|all| (all.names)())
            .unwrap_or_default()
    }

    /// Where a person's own services lie when `XDG_CONFIG_HOME` is set. They start at sign-in without the fence.
    pub(super) fn units_folder(&self) -> Option<PathBuf> {
        let config = self.config_home.as_ref().filter(|dir| dir.is_absolute());
        Some(config?.join("systemd/user"))
    }

    fn config_folder(&self) -> Option<PathBuf> {
        let set = self.config_home.clone().filter(|dir| dir.is_absolute());
        set.or_else(|| Some(self.home.as_ref()?.join(".config")))
    }

    /// Where Git looks for settings and hooks of the person, which it also uses in a program without the fence.
    fn git_folder(&self) -> Option<PathBuf> {
        Some(self.config_folder()?.join("git"))
    }

    /// Where a desktop on Linux writes down the person's own folders.
    fn user_folders_file(&self) -> Option<PathBuf> {
        let is_there = !cfg!(target_os = "macos");
        is_there
            .then(|| self.config_folder())?
            .map(|dir| dir.join("user-dirs.dirs"))
    }

    /// Where GOAT's extension saves an agent's downloads, below the folder that a browser uses. The browser would follow a
    /// link there, also into a folder that is closed to agents. Another folder that the person chose in the browser is not known.
    fn browser_downloads(&self) -> Option<PathBuf> {
        let home = self.home.as_deref()?;
        let named = (self.user_folders_file())
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| download_folder(&text, home));
        Some(
            named
                .unwrap_or_else(|| home.join("Downloads"))
                .join("goat-downloads"),
        )
    }

    /// What agents only read besides the places that are the same for everybody.
    pub(super) fn read_only_places(&self) -> Vec<PathBuf> {
        let places = [
            self.units_folder(),
            self.git_folder(),
            self.user_folders_file(),
            self.browser_downloads(),
        ];
        places
            .into_iter()
            .flatten()
            .chain(self.loaded_by_shells())
            .collect()
    }

    /// What the startup files of the person's shells load. Those files stay as they are, so an agent cannot add to this.
    fn loaded_by_shells(&self) -> Vec<PathBuf> {
        let Some(home) = &self.home else {
            return Vec::new();
        };
        let folders = [Some(home), self.zdotdir.as_ref()].into_iter().flatten();
        let startup: Vec<PathBuf> = folders
            .flat_map(|folder| SHELL_FILES.iter().map(|name| folder.join(name)))
            .collect();
        let loaded = goat2_engine_api::vault_fence::loaded_by_shells(&startup, home);
        if loaded.is_cut {
            tracing::warn!(
                "the startup files of the shells load more files than GOAT can keep from being changed by agents"
            );
        }
        loaded.files
    }

    /// Where a program that GOAT starts without the fence looks for its settings.
    pub(super) fn settings_of(&self, tool: Tool) -> Vec<PathBuf> {
        let env = goat2_sandbox::ToolEnv {
            home: self.home.as_deref(),
            config_home: self.config_home.as_deref(),
            aws_config_file: self.aws_config_file.as_deref(),
            aws_credentials_file: self.aws_credentials_file.as_deref(),
            op_config_dir: self.op_config_dir.as_deref(),
        };
        match tool {
            Tool::Aws => env.aws_settings(),
            Tool::Op => env.op_settings(),
        }
    }
}

/// The startup files of the usual shells, in the order in which one can use what another one set.
const SHELL_FILES: &[&str] = &[
    ".profile",
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".bash_profile",
    ".bash_login",
    ".bashrc",
];

/// What this process says about folders for GOAT's helpers ([goat2_engine_api::vault_fence::HostFolder]).
#[derive(Debug, Clone, Copy)]
pub struct HostFolders {
    pub open: fn() -> Vec<PathBuf>,
    pub for_policy: fn() -> Vec<PathBuf>,
    pub knows_all: fn() -> bool,
    pub names: fn() -> Vec<PathBuf>,
}

impl HostFolders {
    pub const OF_THIS_PROCESS: Self = Self {
        open: goat2_engine_api::vault_fence::open_host_folders,
        for_policy: goat2_engine_api::vault_fence::host_folders_for_policy,
        knows_all: goat2_engine_api::vault_fence::knows_all_host_folders,
        names: goat2_engine_api::vault_fence::host_folder_names,
    };
}

/// `XDG_DOWNLOAD_DIR` from the text of `user-dirs.dirs`. A desktop writes it as a path below `$HOME` or a full one.
fn download_folder(text: &str, home: &Path) -> Option<PathBuf> {
    let mut found = None;
    for line in text.lines() {
        let Some(value) = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=") else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        found = match value.strip_prefix("$HOME") {
            Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
            None => Some(PathBuf::from(value)).filter(|path| path.is_absolute()),
        };
    }
    found
}

/// GOAT's terminal server looks there too when `XDG_RUNTIME_DIR` is not set. Also when it is missing now: a host can
/// start before its user signs in, and the session bus appears there later.
fn system_runtime_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: infallible query.
        Some(format!("/run/user/{}", unsafe { libc::geteuid() }).into())
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// Every data folder this host knows by name, its own first, whether or not it exists.
pub(super) fn data_folders(data_dir: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let defaults = (home.into_iter()).flat_map(|home| DATA_FOLDERS.iter().map(|n| home.join(n)));
    std::iter::once(data_dir.to_path_buf())
        .chain(defaults.filter(|folder| folder != data_dir))
        .collect()
}

/// Made once for as long as the fence is on, before the first fenced start.
#[derive(Debug)]
pub(super) struct Records {
    /// This host's own data folder comes first.
    pub(super) data_dirs: Vec<FenceDataDir>,
    /// Of the last start, because the runtime folder can appear later.
    terminal_folders: RwLock<Vec<PathBuf>>,
    /// The real path of the running program.
    pub(super) host_program: PathBuf,
    pub(super) launcher: PathBuf,
    pub(super) env: HostEnv,
}

impl Records {
    #[cfg(unix)]
    pub(super) fn make(
        data_dir: &Path,
        env: &HostEnv,
        host_program: &Path,
        launcher: &Path,
    ) -> Result<Self, FenceStartError> {
        let failed = |code: &'static str| {
            move |err: io::Error| FenceStartError::refused(code, err.to_string())
        };
        let home = env.home.as_deref().ok_or_else(|| {
            FenceStartError::refused("data_folder_unusable", "there is no home folder")
        })?;
        // A folder that appears later could not be hidden from an agent that runs already.
        for folder in data_folders(data_dir, Some(home)) {
            make_missing(&folder, 0o700).map_err(failed("data_folder_unusable"))?;
        }
        // These start programs at sign-in. Only a folder that exists can be protected on every system.
        let sign_in = if cfg!(target_os = "macos") {
            goat2_host_service::service::launchd::agents_dir(home)
        } else {
            home.join(".config/systemd/user")
        };
        make_missing(&sign_in, 0o755).map_err(failed("startup_folder_unusable"))?;
        let terminal_folders = make_terminal_folders(env)?;
        check_terminal_socket(env.terminal_socket.as_deref(), &terminal_folders)?;
        let records = Self {
            data_dirs: FenceDataDir::record_all(data_dir, Some(home))
                .map_err(failed("data_folder_unusable"))?,
            terminal_folders: RwLock::new(terminal_folders),
            host_program: std::fs::canonicalize(host_program)
                .map_err(failed("installation_unusable"))?,
            launcher: launcher.to_path_buf(),
            env: env.clone(),
        };
        records.install_paths()?;
        Ok(records)
    }

    /// Elsewhere no machine can put up the fence, so nobody asks.
    #[cfg(not(unix))]
    pub(super) fn make(
        _data_dir: &Path,
        _env: &HostEnv,
        _host_program: &Path,
        _launcher: &Path,
    ) -> Result<Self, FenceStartError> {
        Err(FenceStartError::refused("system_unsupported", ""))
    }

    /// Before each start: make the folders of sockets that people's terminals open later. The fence on Linux can hide only
    /// what exists.
    pub(super) fn prepare_start(&self) -> Result<(), FenceStartError> {
        #[cfg(unix)]
        {
            let folders = make_terminal_folders(&self.env)?;
            *(self.terminal_folders.write()).unwrap_or_else(PoisonError::into_inner) = folders;
        }
        self.make_tmux_folders();
        make_open_host_folders();
        #[cfg(unix)]
        if self.env.missing_names_stay_open {
            make_read_only_places(&self.env).map_err(|error| {
                FenceStartError::refused("startup_folder_unusable", error.to_string())
            })?;
        }
        #[cfg(unix)]
        if !self.env.missing_names_stay_open {
            make_ordinary_folders(&self.env);
        }
        Ok(())
    }

    pub(super) fn terminal_folders(&self) -> Vec<PathBuf> {
        let folders = self.terminal_folders.read();
        folders.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The running host's own data folder.
    pub(super) fn data_dir(&self) -> &Path {
        self.data_dirs
            .first()
            .map_or(Path::new(""), |dir| &dir.path)
    }

    /// Everything that decides which host and launcher start next. Looked up anew for each start, because an update can
    /// add links.
    pub(super) fn install_paths(&self) -> Result<Vec<PathBuf>, FenceStartError> {
        #[cfg(unix)]
        {
            let unusable = |err: std::io::Error| {
                FenceStartError::refused("installation_unusable", err.to_string())
            };
            let inputs = goat2_sandbox::InstallInputs {
                host_program: &self.host_program,
                launcher: &self.launcher,
                links: &self.launcher_links(),
                files: &self.service_files().map_err(unusable)?,
            };
            goat2_sandbox::install_paths(&inputs, self.env.home.as_deref()).map_err(unusable)
        }
        #[cfg(not(unix))]
        Err(FenceStartError::refused(
            "system_unsupported",
            self.launcher.display().to_string(),
        ))
    }

    fn launcher_links(&self) -> Vec<PathBuf> {
        let home = self.env.home.iter();
        home.flat_map(|home| {
            LAUNCHER_LINKS
                .iter()
                .map(|n| home.join(".local/bin").join(n))
        })
        .collect()
    }

    /// Service definitions of GOAT outside the folders the fence protects anyway, and the AppImage.
    #[cfg(unix)]
    fn service_files(&self) -> std::io::Result<Vec<PathBuf>> {
        let mut files = Vec::from_iter(self.env.app_image.clone());
        let Some(units) = self.env.units_folder() else {
            return Ok(files);
        };
        let Some(entries) = goat2_sandbox::if_there(&units, std::fs::read_dir(&units))? else {
            return Ok(files);
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_name().to_string_lossy().contains("goat2") {
                files.push(entry.path());
            }
        }
        Ok(files)
    }

    /// The installation as it is now. Every link that leads into it counts, so a new one is a change too.
    pub(super) fn installation(&self) -> Installation {
        let mut paths = self.install_paths().unwrap_or_default();
        let switched = paths
            .iter()
            .flat_map(|root| ["current", "previous"].map(|n| root.join(n)));
        paths.extend(switched.collect::<Vec<_>>());
        paths.extend([self.host_program.clone(), self.launcher.clone()]);
        Installation(
            (paths.into_iter())
                .map(|path| {
                    let stamp = FileStamp::of(&path);
                    (path, stamp)
                })
                .collect(),
        )
    }

    /// The sockets of display servers that exist now. None when they could not be listed.
    pub(super) fn display_sockets(&self) -> Option<Vec<PathBuf>> {
        goat2_sandbox::display_sockets(
            self.env.runtime_dir.as_deref(),
            self.env.display.as_deref(),
            self.env.wayland_display.as_deref(),
        )
        .ok()
    }

    /// People start tmux at any time. Without the folder the check in [super::ended_by] still notices it, but only at the
    /// next turn.
    fn make_tmux_folders(&self) {
        #[cfg(target_os = "linux")]
        for folder in goat2_sandbox::tmux_folders(self.env.tmux_tmpdir.as_deref()) {
            // tmux uses /tmp instead of a parent that does not exist. Making the parent would hide a server that runs
            // already from new clients.
            if !folder.parent().is_some_and(Path::is_dir) {
                continue;
            }
            // tmux refuses a folder that others can use.
            if let Err(error) = make_missing(&folder, 0o700) {
                tracing::warn!(%error, ?folder, "the folder for tmux sockets was not made");
            }
        }
    }
}

/// Make what agents only read and what is missing, because on Linux only what exists can be protected.
#[cfg(unix)]
fn make_read_only_places(env: &HostEnv) -> io::Result<()> {
    // What this user cannot make, such as a folder on a disk that is not there, an agent cannot make either.
    let unless_nobody_can = |place: &Path, made: io::Result<()>| match made {
        Err(error) if !super::reach::can_appear(place) => {
            tracing::warn!(%error, "a place that agents only read was not made");
            Ok(())
        }
        made => made,
    };
    // A person can keep these elsewhere, and an agent could make what such a link leads to.
    let at_its_end = |place: &Path| {
        let end = super::reach::end_of_links(place).unwrap_or_else(|| place.to_path_buf());
        if end != place && end.symlink_metadata().is_err() {
            tracing::info!(path = ?end, "making what a link of the person's settings leads to");
        }
        end
    };
    if let Some(file) = env.user_folders_file() {
        let made = make_user_folders_file(&at_its_end(&file));
        unless_nobody_can(&file, made)?;
    }
    let folders = [env.git_folder(), env.browser_downloads()];
    for folder in folders.into_iter().flatten() {
        unless_nobody_can(&folder, make_missing(&at_its_end(&folder), 0o755))?;
    }
    Ok(())
}

/// The fence keeps missing folders above a protected name missing. Programs of all kinds use these two, so a new Mac needs them.
#[cfg(unix)]
fn make_ordinary_folders(env: &HostEnv) {
    for name in [".config", ".local/share"] {
        let folder = env.home.as_ref().map(|home| home.join(name));
        if let Some(Err(error)) = folder.map(|folder| make_missing(&folder, 0o755)) {
            tracing::warn!(%error, name, "a folder that agents cannot make themselves was not made");
        }
    }
}

/// Without this file a browser uses the folder that is named here. An agent could write another one into it.
#[cfg(unix)]
fn make_user_folders_file(file: &Path) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        make_missing(folder, 0o700)?;
    }
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file);
    match made {
        Ok(mut made) => io::Write::write_all(&mut made, b"XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n"),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// A helper that starts later makes its folder itself. The fence on Linux can hide it only when it is there already.
fn make_open_host_folders() {
    #[cfg(target_os = "linux")]
    for folder in goat2_engine_api::vault_fence::own_host_folders() {
        if let Err(error) = make_missing(&folder, 0o700) {
            tracing::warn!(%error, "a folder for GOAT's helpers was not made");
        }
    }
}

#[cfg(unix)]
fn make_terminal_folders(env: &HostEnv) -> Result<Vec<PathBuf>, FenceStartError> {
    let home = env.home.as_deref().unwrap_or(Path::new(""));
    // Only the system makes the runtime folder. The policy names the terminal's folder in it anyway.
    let runtime = env.runtime_dir.as_deref().filter(|dir| dir.is_dir());
    goat2_sandbox::prepare_terminal_folders(home, runtime, env.state_home.as_deref())
        .map_err(|err| FenceStartError::refused("terminal_folder_unusable", err.to_string()))
}

/// What stood at the names a session's fence hides when it started. A name that was free then is not hidden, and a
/// service that starts again makes a new file under its old name, which takes the cover away with the old one.
#[derive(Debug)]
pub(super) struct HiddenPlaces(BTreeMap<PathBuf, Standing>);

impl HiddenPlaces {
    /// Call it before the launcher starts, so that a change in between counts as one.
    pub(super) fn of(names: &[PathBuf]) -> Self {
        let standing = names.iter().map(|name| (name.clone(), Standing::at(name)));
        Self(standing.collect())
    }

    /// Whether something stands at one of these names, or at one of `more`, that did not stand there then. This helps
    /// against services that start by chance. An agent that moves a new socket away in time is not noticed.
    pub(super) fn has_new(&self, more: &[PathBuf]) -> bool {
        self.0.keys().chain(more).any(|name| {
            let now = Standing::at(name);
            now != Standing::Nothing && self.0.get(name) != Some(&now)
        })
    }
}

/// Which entry stands at a name, and what it leads to. A cover stays on both for as long as they are the same.
#[derive(Debug, PartialEq, Eq)]
enum Standing {
    /// Also for a link that leads nowhere.
    Nothing,
    /// The name cannot be looked up, for example because somebody took away the permission.
    Unknown,
    At {
        real: PathBuf,
        entry: Made,
        target: Made,
    },
}

impl Standing {
    fn at(name: &Path) -> Self {
        let look = || {
            io::Result::Ok(Self::At {
                entry: Made::of(&name.symlink_metadata()?),
                target: Made::of(&name.metadata()?),
                real: std::fs::canonicalize(name)?,
            })
        };
        look().unwrap_or_else(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Self::Nothing,
            _ => Self::Unknown,
        })
    }
}

/// One file or folder, and no later one that got its inode number.
#[derive(Debug, PartialEq, Eq)]
struct Made {
    #[cfg(unix)]
    id: (u64, u64),
    /// When it was made. The time of the last change says less: udev sets that of a device again without replacing it.
    /// Where the file system does not know, the last change has to do for a file. For a folder it cannot, because it moves
    /// with every socket made in it.
    time: Option<std::time::SystemTime>,
}

impl Made {
    fn of(meta: &std::fs::Metadata) -> Self {
        let changed = || (!meta.is_dir()).then(|| meta.modified().ok()).flatten();
        Self {
            #[cfg(unix)]
            id: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
            time: meta.created().ok().or_else(changed),
        }
    }
}

/// What an update or a reinstallation changes: which files the host, the launcher and the links to them are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Installation(Vec<(PathBuf, Option<FileStamp>)>);

/// One entry and what it leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    real: PathBuf,
    entry: (u64, u64),
    target: (u64, u64),
    /// Size and time of the last change. None for a folder, because an update that only prepares a version changes those.
    content: Option<(u64, Option<std::time::SystemTime>)>,
}

impl FileStamp {
    /// None when nothing is there, or it leads nowhere.
    #[cfg(unix)]
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let entry = path.symlink_metadata().ok()?;
        let target = path.metadata().ok()?;
        Some(Self {
            real: std::fs::canonicalize(path).ok()?,
            entry: (entry.dev(), entry.ino()),
            target: (target.dev(), target.ino()),
            content: (!target.is_dir()).then(|| (target.size(), target.modified().ok())),
        })
    }

    #[cfg(not(unix))]
    fn of(_path: &Path) -> Option<Self> {
        None
    }
}

/// Leaves whatever is there, also a link. The launcher decides what to do with that.
#[cfg(unix)]
fn make_missing(folder: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match folder.symlink_metadata() {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => std::fs::DirBuilder::new()
            .recursive(true)
            .mode(mode)
            .create(folder),
        Err(err) => Err(err),
    }
}

/// The fence hides the two folders of the terminal server. A socket set by hand must lie in one of them.
#[cfg(unix)]
fn check_terminal_socket(
    socket: Option<&Path>,
    folders: &[PathBuf],
) -> Result<(), FenceStartError> {
    let Some(socket) = socket else {
        return Ok(());
    };
    if is_in_one_of(socket, folders) {
        return Ok(());
    }
    Err(FenceStartError::refused(
        "terminal_socket_elsewhere",
        format!("HC_SOCKET names {socket:?}, which the fence does not hide"),
    ))
}

#[cfg(unix)]
fn is_in_one_of(socket: &Path, folders: &[PathBuf]) -> bool {
    let has_parent_part = (socket.components()).any(|part| part == std::path::Component::ParentDir);
    let is_link = socket
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_symlink());
    if !socket.is_absolute() || has_parent_part || is_link {
        return false;
    }
    // The terminal server makes missing folders below its own.
    let existing = (socket.ancestors().skip(1)).find(|above| above.symlink_metadata().is_ok());
    let Some(real) = existing.and_then(|above| std::fs::canonicalize(above).ok()) else {
        return false;
    };
    (folders
        .iter()
        .filter_map(|folder| std::fs::canonicalize(folder).ok()))
    .any(|folder| real.starts_with(folder))
}
