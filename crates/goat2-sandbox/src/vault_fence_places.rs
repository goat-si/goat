//! Places outside GOAT's data folders that the fence closes: sockets that act for whoever connects, and files that
//! start programs later.

use std::io;
use std::path::{Path, PathBuf};

/// The files zsh reads, below `ZDOTDIR` or the home folder.
const ZSH_FILES: &[&str] = &[".zshenv", ".zprofile", ".zshrc", ".zlogin", ".zlogout"];

/// What else starts programs for a person later, below the home folder, on every system. The two ssh files decide
/// what a connection runs.
const STARTUP_NAMES: &[&str] = &[
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".bashrc",
    ".profile",
    ".config/fish",
    ".ssh/config",
    ".ssh/authorized_keys",
    // Git runs what these name, also for programs without the fence.
    ".gitconfig",
    ".config/git",
    // It starts nothing. GOAT's extension saves an agent's downloads here, and the person's browser would follow a link.
    "Downloads/goat-downloads",
];

/// An app in a simulator runs outside the fence and reads this Mac's files. GOAT's device tools can open one, so an agent must not
/// put its own program in the place of an app that is there.
const MACOS_STARTUP_NAMES: &[&str] = &["Library/LaunchAgents", "Library/Developer/CoreSimulator"];

const LINUX_STARTUP_NAMES: &[&str] = &[
    ".xprofile",
    ".config/systemd/user",
    ".local/share/systemd/user",
    ".local/share/dbus-1/services",
    ".config/environment.d",
    ".config/autostart",
];

/// Sockets of container services. Each can start a program that sees the whole disk.
const CONTAINER_SOCKETS: &[&str] = &[
    "/var/run/docker.sock",
    "/run/docker.sock",
    "/run/podman",
    "/run/containerd",
];

/// The same, below the home folder.
const HOME_CONTAINER_SOCKETS: &[&str] = &[
    ".docker/run",
    ".docker/desktop",
    ".colima",
    ".orbstack/run",
    ".rd",
    ".local/share/containers/podman/machine",
];

/// The most names of Wayland servers that are looked at in the runtime folder, where an agent can make any number.
const MAX_WAYLAND_NAMES: usize = 64;
/// Where X11 servers put their sockets, on every system.
const X11_FOLDER: &str = "/tmp/.X11-unix";
/// An X11 server for display n listens on this port plus n, when it uses TCP at all.
const X11_FIRST_PORT: u16 = 6000;
/// Makes key presses and clicks on Linux, for users that may open it.
const LINUX_INPUT_DEVICE: &str = "/dev/uinput";

/// What the environment of a host says about where `aws` and `op` look for their settings.
///
/// GOAT starts both without the fence, because they need the person's sign-in. Settings of `aws` can name programs, and
/// its folder `cli` holds aliases that run commands. Whether those of `op` can is not known.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToolEnv<'a> {
    pub home: Option<&'a Path>,
    /// `XDG_CONFIG_HOME`, when set.
    pub config_home: Option<&'a Path>,
    /// `AWS_CONFIG_FILE`, when set.
    pub aws_config_file: Option<&'a Path>,
    /// `AWS_SHARED_CREDENTIALS_FILE`, when set.
    pub aws_credentials_file: Option<&'a Path>,
    /// `OP_CONFIG_DIR`, when set.
    pub op_config_dir: Option<&'a Path>,
}

impl ToolEnv<'_> {
    /// Files and the folder `cli` that `aws` reads. A path can be one that nothing can be done with, such as a relative one.
    pub fn aws_settings(&self) -> Vec<PathBuf> {
        let in_home = |name: &str| self.home.map(|home| home.join(name));
        without_repeats([
            self.aws_config_file.map(|path| self.without_tilde(path)),
            self.aws_credentials_file
                .map(|path| self.without_tilde(path)),
            in_home(".aws/config"),
            in_home(".aws/credentials"),
            in_home(".aws/cli"),
        ])
    }

    /// Folders in which `op` looks for its settings, in its order. It uses the first that exists.
    pub fn op_settings(&self) -> Vec<PathBuf> {
        let in_home = |name: &str| self.home.map(|home| home.join(name));
        let in_config = |name: &str| self.config_home.map(|dir| dir.join(name));
        without_repeats([
            self.op_config_dir.map(Path::to_path_buf),
            in_home(".op"),
            in_config(".op"),
            in_home(".config/op"),
            in_config("op"),
        ])
    }

    /// `aws` takes `~` in these for the home folder.
    fn without_tilde(&self, path: &Path) -> PathBuf {
        match (path.strip_prefix("~"), self.home) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => path.to_path_buf(),
        }
    }
}

fn without_repeats<const N: usize>(paths: [Option<PathBuf>; N]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for path in paths.into_iter().flatten() {
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// Those of `paths` that a policy can name. The others would make it unusable, and a device such as `/dev/null` has to
/// stay writable for everybody.
pub(super) fn protectable(paths: &[PathBuf]) -> impl Iterator<Item = PathBuf> + '_ {
    (paths.iter())
        .filter(|path| {
            path.is_absolute()
                && !path.as_os_str().as_encoded_bytes().contains(&0)
                && !(path.components()).any(|part| part == std::path::Component::ParentDir)
                && (path.metadata()).map_or(true, |meta| meta.is_file() || meta.is_dir())
        })
        .cloned()
}

/// Files and folders that start programs later, for [super::VaultFencePolicy::startup_paths].
pub(super) fn startup_paths(home: Option<&Path>, zdotdir: Option<&Path>) -> Vec<PathBuf> {
    let of_system = if cfg!(target_os = "macos") {
        MACOS_STARTUP_NAMES
    } else {
        LINUX_STARTUP_NAMES
    };
    let zsh = [home, zdotdir].into_iter().flatten();
    let mut out: Vec<PathBuf> = zsh
        .flat_map(|dir| ZSH_FILES.iter().map(|name| dir.join(name)))
        .collect();
    if let Some(home) = home {
        let names = STARTUP_NAMES.iter().chain(of_system);
        out.extend(names.map(|name| home.join(name)));
    }
    out
}

/// The file in which macOS keeps the full paths of git, clang and the other tools in `/usr/bin` that only lead to the real ones. Whoever starts
/// one of those, also outside the fence, starts what this file names. They work without writing to it. For [super::FenceInputs::settings_paths]. None on other systems.
pub fn system_tool_paths() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return user_temp_dir().map(|folder| folder.join("xcrun_db"));
    #[cfg(not(target_os = "macos"))]
    None
}

/// The folder for temporary files that the system gives this user, whatever `TMPDIR` says.
#[cfg(target_os = "macos")]
fn user_temp_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut name = vec![0u8; 1024];
    // SAFETY: the buffer is valid for its whole length.
    let length = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            name.as_mut_ptr().cast(),
            name.len(),
        )
    };
    // It counts the final zero.
    name.truncate(length.checked_sub(1).filter(|end| *end < name.len())?);
    let folder = PathBuf::from(std::ffi::OsString::from_vec(name));
    folder.is_absolute().then_some(folder)
}

/// Sockets of container services and of tmux, whether or not they exist.
pub(super) fn service_sockets(home: Option<&Path>, tmux_tmpdir: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = CONTAINER_SOCKETS.iter().map(PathBuf::from).collect();
    if let Some(home) = home {
        out.extend(HOME_CONTAINER_SOCKETS.iter().map(|name| home.join(name)));
    }
    out.extend(tmux_folders(tmux_tmpdir));
    out
}

/// Where tmux of this user puts its sockets. Whoever reaches one can run commands in its terminals.
///
/// On Linux only a folder that exists can be hidden, so a host makes them before it starts an agent.
pub fn tmux_folders(tmux_tmpdir: Option<&Path>) -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        // SAFETY: infallible query.
        let folder = format!("tmux-{}", unsafe { libc::geteuid() });
        let parents = [Some(Path::new("/tmp")), tmux_tmpdir];
        (parents.into_iter().flatten())
            .map(|dir| dir.join(&folder))
            .collect()
    }
    #[cfg(not(unix))]
    {
        let _ = tmux_tmpdir;
        Vec::new()
    }
}

/// The sockets of the display servers that exist now. Whoever reaches one can send input to every window.
///
/// On Linux a socket that appears during a session cannot be hidden from it, so a host asks again before each turn and
/// ends the session when the answer names a new one.
pub fn display_sockets(
    runtime_dir: Option<&Path>,
    display: Option<&str>,
    wayland_display: Option<&str>,
) -> io::Result<Vec<PathBuf>> {
    let mut out = vec![PathBuf::from(X11_FOLDER)];
    // A path for XQuartz and a few servers. The number of the screen can follow it.
    if let Some(display) = display {
        let path = display.strip_prefix("unix:").unwrap_or(display);
        if path.starts_with('/') {
            out.push(path.into());
            out.extend(path.rsplit_once('.').map(|(socket, _)| socket.into()));
        }
    }
    if let Some(name) = wayland_display.filter(|name| !name.is_empty()) {
        // An absolute name replaces the folder.
        out.push(runtime_dir.unwrap_or(Path::new("/")).join(name));
    }
    if let Some(dir) = runtime_dir {
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                let mut found = Vec::new();
                for entry in entries {
                    let entry = entry?;
                    if entry
                        .file_name()
                        .as_encoded_bytes()
                        .starts_with(b"wayland-")
                    {
                        found.push(entry.path());
                    }
                }
                // Servers count up from wayland-0, so the short names are theirs.
                found.sort_by_key(|path| (path.as_os_str().len(), path.clone()));
                out.extend(found.into_iter().take(MAX_WAYLAND_NAMES));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    out.retain(|path| path.symlink_metadata().is_ok());
    out.sort();
    out.dedup();
    Ok(out)
}

/// What the fence hides because of displays and input, also when it is not there yet.
pub(super) fn input_paths(
    runtime_dir: Option<&Path>,
    display: Option<&str>,
    wayland_display: Option<&str>,
) -> io::Result<Vec<PathBuf>> {
    let mut out = vec![PathBuf::from(X11_FOLDER)];
    if cfg!(target_os = "linux") {
        out.push(LINUX_INPUT_DEVICE.into());
    }
    out.extend(display_sockets(runtime_dir, display, wayland_display)?);
    Ok(out)
}

/// The port of a display that is reached over TCP, for example through ssh.
pub(super) fn display_port(display: &str) -> Option<u16> {
    let (host, rest) = display.rsplit_once(':')?;
    if host.is_empty() || host == "unix" || host.contains('/') {
        return None;
    }
    let number = rest.split('.').next()?;
    X11_FIRST_PORT.checked_add(number.parse().ok()?)
}

/// The socket files in a D-Bus address list. Abstract sockets have no file.
pub(super) fn session_bus_sockets(address: &str) -> Vec<PathBuf> {
    address
        .split(';')
        .filter_map(|one| one.trim().strip_prefix("unix:"))
        .flat_map(|keys| keys.split(','))
        .filter_map(|pair| pair.strip_prefix("path="))
        .filter_map(percent_decoded)
        .map(PathBuf::from)
        .collect()
}

fn percent_decoded(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            out.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}
