//! What this host found and made when the fence was turned on: its data folders, the folders of the terminal socket and
//! its installation.

use std::io;
use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::FenceStartError;
use goat2_sandbox::FenceDataDir;

/// The names of GOAT's data folders in the home folder, one for each release channel.
const DATA_FOLDERS: &[&str] = &[".goat2", ".goat2-dev", ".goat2-release"];
/// Programs of this host that people and services start through a link.
const LAUNCHER_LINKS: &[&str] = &["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"];

/// What this host's own environment says about places. Agents have no say in it.
#[derive(Debug, Clone, Default)]
pub struct HostEnv {
    pub home: Option<PathBuf>,
    /// `XDG_RUNTIME_DIR`, or `/run/user/<uid>` on Linux when that is not set.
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
        }
    }
}

/// GOAT's terminal server looks there too when `XDG_RUNTIME_DIR` is not set.
fn system_runtime_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: infallible query.
        let folder = PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() }));
        folder.is_dir().then_some(folder)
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
    pub(super) terminal_folders: Vec<PathBuf>,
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
        let terminal_folders = goat2_sandbox::prepare_terminal_folders(
            home,
            env.runtime_dir.as_deref(),
            env.state_home.as_deref(),
        )
        .map_err(failed("terminal_folder_unusable"))?;
        check_terminal_socket(env.terminal_socket.as_deref(), &terminal_folders)?;
        let records = Self {
            data_dirs: FenceDataDir::record_all(data_dir, Some(home))
                .map_err(failed("data_folder_unusable"))?,
            terminal_folders,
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

    /// The running host's own data folder.
    pub(super) fn data_dir(&self) -> &Path {
        self.data_dirs
            .first()
            .map_or(Path::new(""), |dir| &dir.path)
    }

    pub(super) fn is_in_data_folder(&self, path: &Path) -> bool {
        self.data_dirs.iter().any(|dir| path.starts_with(&dir.path))
    }

    /// Everything that decides which host and launcher start next. Looked up anew for each start, because an update can
    /// add links.
    pub(super) fn install_paths(&self) -> Result<Vec<PathBuf>, FenceStartError> {
        #[cfg(unix)]
        {
            let inputs = goat2_sandbox::InstallInputs {
                host_program: &self.host_program,
                launcher: &self.launcher,
                links: &self.launcher_links(),
                files: &self.service_files(),
            };
            goat2_sandbox::install_paths(&inputs, self.env.home.as_deref())
                .map_err(|err| FenceStartError::refused("installation_unusable", err.to_string()))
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
    fn service_files(&self) -> Vec<PathBuf> {
        let units = self
            .env
            .config_home
            .iter()
            .map(|dir| dir.join("systemd/user"));
        let entries = units
            .filter_map(|dir| std::fs::read_dir(dir).ok())
            .flatten();
        let ours = |name: &std::ffi::OsStr| name.to_string_lossy().contains("goat2");
        (entries.flatten().map(|entry| entry.path()))
            .filter(|path| path.file_name().is_some_and(ours))
            .chain(self.env.app_image.clone())
            .collect()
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

    /// The sockets of display servers that exist now, and which files they are. None when they could not be listed.
    pub(super) fn display_sockets(&self) -> Option<Vec<DisplaySocket>> {
        let sockets = goat2_sandbox::display_sockets(
            self.env.runtime_dir.as_deref(),
            self.env.display.as_deref(),
            self.env.wayland_display.as_deref(),
        )
        .ok()?;
        let stamped = sockets.into_iter().map(|path| {
            let stamp = FileStamp::of(&path);
            DisplaySocket { path, stamp }
        });
        Some(stamped.collect())
    }
}

/// A display server that starts again makes a new file under the old name. The kernel takes the cover away with the old
/// file, so the name alone does not tell whether the fence hides it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DisplaySocket {
    path: PathBuf,
    stamp: Option<FileStamp>,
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
