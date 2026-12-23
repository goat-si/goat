//! The Vault fence: what a full-access agent must not reach although it runs without a sandbox.
//!
//! Unlike [crate::SandboxPolicy], which denies by default, this policy leaves everything open except GOAT's
//! data folders, a few sockets, one TCP port and a few syscalls. Each data folder is hidden as a whole and
//! only listed subfolders are shown again, so a file or folder a later version adds stays hidden.
//!
//! This module holds the policy, its checks and the plan all systems share. `linux/vault_fence.rs` and
//! `macos_vault_fence.rs` enforce the plan.

#[cfg(unix)]
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::policy::MAX_POLICY_BYTES;

#[cfg(unix)]
#[path = "vault_fence_install.rs"]
mod install;
#[cfg(unix)]
#[path = "vault_fence_paths.rs"]
mod paths;
#[cfg(unix)]
#[path = "vault_fence_plan.rs"]
mod plan;
#[cfg(unix)]
pub use install::{InstallInputs, install_paths, prepare_terminal_folders, terminal_folders};
#[cfg(all(test, unix))]
pub(crate) use plan::plan_for_homes;

/// The only [VaultFencePolicy::version] this build accepts.
pub const VAULT_FENCE_POLICY_VERSION: u32 = 3;
/// Most entries in one list of a policy.
pub const MAX_VAULT_FENCE_PATHS: usize = 256;

/// Data subfolders an agent works in: managed worktrees, title-only projects, the bare repositories managed
/// worktrees commit into, and files its browser downloaded.
pub const FENCE_WRITABLE_DIRS: &[&str] = &["worktrees", "projects", "repos", "agent-downloads"];

/// Data subfolders an agent only reads: attachments, skill guides, skills, and the shell prefix Claude runs
/// its commands through. Other processes trust these files, so a fenced agent cannot change them. The host
/// reads a thread back from its log, so this includes the session's own thread folder.
pub const FENCE_READ_ONLY_DIRS: &[&str] =
    &["threads", "builtin-skills", "skills", "claude-processes"];

/// Subfolders of a session's own thread folder that its agent writes to. Only the host writes the others
/// (`blobs`, `uploads`, `checkpoints`, `board`) and the files beside them.
pub const FENCE_THREAD_WRITABLE_DIRS: &[&str] = &["artifacts"];

/// Credentials in a data folder. They are hidden with the folder. They are named as well because a hard link
/// elsewhere would still show them, and because macOS rules follow paths.
///
/// `secret-files` is missing on purpose: a session may be shown its own subfolder of it.
pub const FENCE_SECRET_NAMES: &[&str] = &[
    "secrets",
    "auth",
    "tokens",
    "keys",
    "forge-credentials",
    "mcp-keys",
    "pen",
    "run",
    "cache/mcp-lazy/key",
    "provider-secrets.json",
    "bot-api.json",
];

/// Files in a data folder that hold or control the host's own access.
pub const FENCE_CONTROL_NAMES: &[&str] = &[
    "settings.json",
    "host.json",
    "statev2.sqlite",
    "statev2.sqlite-wal",
    "statev2.sqlite-shm",
];

/// Entries of the runtime folder (`/run/user/<uid>`) that reach the keyring, the session bus, the user's
/// service manager or GOAT's terminals.
pub const FENCE_RUNTIME_NAMES: &[&str] =
    &["bus", "systemd", "dbus-1", "keyring", "gcr", "herdr-core"];

/// How an agent process is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    /// The ordinary sandbox ([crate::SandboxPolicy]).
    Sandboxed,
    /// Full access behind the Vault fence.
    FullAccessVaultFenced,
    /// Full access without a fence, chosen by a person.
    SandboxBypass,
}

/// Why there is no fence. Only some reasons allow a start without one: [Self::allows_unfenced_start].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FenceUnavailable {
    UserNamespaceBlocked,
    LauncherMissing,
    KernelTooOld,
    Unsupported,
    ModeChanged,
    HardLinkedSecret,
    /// A data folder is no longer where, or what, the host recorded when it started.
    DataFolderChanged,
}

impl FenceUnavailable {
    const ALL: [Self; 7] = [
        Self::UserNamespaceBlocked,
        Self::LauncherMissing,
        Self::KernelTooOld,
        Self::Unsupported,
        Self::ModeChanged,
        Self::HardLinkedSecret,
        Self::DataFolderChanged,
    ];

    /// Whether this is something the machine cannot do, whatever its files look like. Only then may the host
    /// start the agent without the fence. Everything else can depend on paths, which an earlier agent may
    /// have prepared, so the start must fail.
    pub const fn allows_unfenced_start(self) -> bool {
        match self {
            Self::UserNamespaceBlocked | Self::LauncherMissing | Self::KernelTooOld => true,
            Self::Unsupported
            | Self::ModeChanged
            | Self::HardLinkedSecret
            | Self::DataFolderChanged => false,
        }
    }

    /// The name used on the status pipe and in JSON.
    pub const fn code(self) -> &'static str {
        match self {
            Self::UserNamespaceBlocked => "user_namespace_blocked",
            Self::LauncherMissing => "launcher_missing",
            Self::KernelTooOld => "kernel_too_old",
            Self::Unsupported => "unsupported",
            Self::ModeChanged => "mode_changed",
            Self::HardLinkedSecret => "hard_linked_secret",
            Self::DataFolderChanged => "data_folder_changed",
        }
    }

    /// What a person can do about it.
    pub const fn remediation(self) -> &'static str {
        match self {
            Self::UserNamespaceBlocked => {
                "This system does not let GOAT's sandbox launcher create a user namespace. On Ubuntu 23.10 \
                 or later, install the AppArmor profile for goat2-sandbox-exec. In a container, allow user \
                 namespaces. Then start a new session."
            }
            Self::LauncherMissing => {
                "The program goat2-sandbox-exec is missing beside goat2-host. Update or reinstall GOAT, \
                 then start a new session."
            }
            Self::KernelTooOld => {
                "The Vault fence needs Linux 6.7 or later with Landlock turned on. Update the kernel, or \
                 add landlock to its list of security modules, then restart this machine."
            }
            Self::Unsupported => {
                "The Vault fence could not be put up, so the agent was not started. The host log names the \
                 step or path that failed."
            }
            Self::ModeChanged => {
                "This session started in another access mode. It gets the Vault fence after its running \
                 work is finished or stopped and the session restarts."
            }
            Self::HardLinkedSecret => {
                "A secret file in GOAT's data folder has a second name (a hard link) outside the hidden \
                 folders, for example from a backup tool. Remove the other name, then start a new session."
            }
            Self::DataFolderChanged => {
                "A GOAT data folder was moved or replaced after GOAT started, so the agent was not started. \
                 The host log names the folder. Put it back, or restart GOAT if you moved it yourself."
            }
        }
    }

    /// The line the launcher writes to its status pipe.
    pub fn status_line(self) -> String {
        format!("fence:{}\n", self.code())
    }

    /// The reason in a launcher's status text. Anything but exactly one [Self::status_line] is no answer.
    pub fn from_status(text: &str) -> Option<Self> {
        let code = text
            .strip_suffix('\n')
            .unwrap_or(text)
            .strip_prefix("fence:")?;
        Self::ALL.into_iter().find(|reason| reason.code() == code)
    }
}

/// Whether a session's agent runs behind the fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FenceStatus {
    Enforced,
    Unavailable { reason: FenceUnavailable },
    Bypassed,
}

impl FenceStatus {
    /// Whether GOAT may use a saved secret for this session without asking a person.
    pub const fn vault_auto_use_allowed(&self) -> bool {
        matches!(self, Self::Enforced)
    }
}

/// The fence was not put up, and the program was not started.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no Vault fence ({}): {detail}", .reason.code())]
pub struct FenceRefusal {
    pub reason: FenceUnavailable,
    /// For the log. It can name paths, never contents.
    pub detail: String,
}

impl FenceRefusal {
    pub fn new(reason: FenceUnavailable, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }

    pub(crate) fn unsupported(detail: impl Into<String>) -> Self {
        Self::new(FenceUnavailable::Unsupported, detail)
    }
}

/// A folder as it was when the host started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderIdentity {
    /// The path without links.
    pub real: PathBuf,
    pub dev: u64,
    pub ino: u64,
}

/// A GOAT data folder and what the host found there when it started. The launcher refuses when that is no
/// longer true, because it would then cover the wrong folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FenceDataDir {
    pub path: PathBuf,
    /// None when no folder was there. The field itself must be present in JSON.
    #[serde(deserialize_with = "Option::deserialize")]
    pub found: Option<FolderIdentity>,
}

impl FenceDataDir {
    /// Look at `path` now.
    #[cfg(unix)]
    pub fn record(path: &Path) -> io::Result<Self> {
        let found = match paths::find(path)? {
            paths::Found::At(real) => Some(paths::folder_identity(real)?),
            paths::Found::Missing | paths::Found::BrokenLink(_) => None,
        };
        Ok(Self {
            path: path.to_path_buf(),
            found,
        })
    }

    /// The running host's data folder first, then the default ones in the home folder. A host calls this
    /// once, when it starts and after it made missing default folders, and keeps the answer.
    #[cfg(unix)]
    pub fn record_all(data_dir: &Path, home: Option<&Path>) -> io::Result<Vec<Self>> {
        let defaults = home.into_iter().flat_map(|home| {
            crate::unix_paths::GOAT_DATA_DIRS
                .iter()
                .map(move |name| home.join(name))
        });
        std::iter::once(data_dir.to_path_buf())
            .chain(defaults.filter(|dir| dir != data_dir))
            .map(|dir| Self::record(&dir))
            .collect()
    }
}

/// What the launcher hides and what it shows again (JSON on `--policy-fd`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultFencePolicy {
    pub version: u32,
    /// GOAT data folders, each hidden as a whole. The first is the running host's own. Another one is skipped
    /// when it never existed, and only its name is hidden when something else is there.
    pub data_dirs: Vec<FenceDataDir>,
    /// Folders or files outside the data folders that the agent may read and not change, and that must exist:
    /// at least the folders of the running host and of the launcher. The launcher refuses a policy that
    /// leaves its own folder writable.
    pub read_only_paths: Vec<PathBuf>,
    /// The running host's program. Like the launcher's, it must be read-only for the agent under every name it has.
    pub host_program: PathBuf,
    /// Folders that must exist as real folders of this user and are hidden: those of the terminal socket. One that
    /// appears later could not be hidden from a running agent.
    pub required_folders: Vec<PathBuf>,
    /// Credentials, in a data folder or elsewhere.
    #[serde(default)]
    pub secret_paths: Vec<PathBuf>,
    /// The host's settings, address and state files.
    #[serde(default)]
    pub control_paths: Vec<PathBuf>,
    /// The host's own ports. Linux and macOS match the port alone, so each is refused on every address.
    #[serde(default)]
    pub denied_loopback_ports: Vec<u16>,
    /// Folders inside data folders that the agent may read and write. One that does not exist when the agent
    /// starts stays hidden for the whole session, also when the host creates it later. A thread folder is
    /// refused here, because the host reads the thread back from it.
    #[serde(default)]
    pub visible_subdirs: Vec<PathBuf>,
    /// The same for folders the agent may only read. A folder in both lists is read-only.
    #[serde(default)]
    pub read_only_subdirs: Vec<PathBuf>,
    /// Sockets, or folders that hold them, outside the data folders.
    #[serde(default)]
    pub hidden_sockets: Vec<PathBuf>,
}

/// What a host knows when it builds a [VaultFencePolicy].
#[derive(Debug, Clone, Copy)]
pub struct FenceInputs<'a> {
    /// From [FenceDataDir::record_all] when the host started. The running host's own folder comes first.
    pub data_dirs: &'a [FenceDataDir],
    /// The folders that hold the running host and the launcher, and whatever else decides which host starts
    /// next, for example the link or script a service starts.
    pub install_paths: &'a [PathBuf],
    /// The running host's program.
    pub host_program: &'a Path,
    /// From [prepare_terminal_folders].
    pub terminal_folders: &'a [PathBuf],
    /// The home folder.
    pub home: Option<&'a Path>,
    /// `XDG_RUNTIME_DIR`, or `/run/user/<uid>` when that is not set.
    pub runtime_dir: Option<&'a Path>,
    /// `XDG_STATE_HOME`, when set.
    pub state_home: Option<&'a Path>,
    /// `DBUS_SESSION_BUS_ADDRESS`, when set.
    pub session_bus_address: Option<&'a str>,
    /// The ports the host serves people on.
    pub host_ports: &'a [u16],
    /// This session's thread folder. Its [FENCE_THREAD_WRITABLE_DIRS] become writable when they exist. The
    /// rest stays read-only.
    pub thread_dir: Option<&'a Path>,
    /// Writable folders in the data folder for this session alone, such as its provider home.
    pub session_dirs: &'a [PathBuf],
    /// The same, read-only: the session's delivered files.
    pub session_read_only_dirs: &'a [PathBuf],
    /// Further sockets, such as a terminal socket set by hand.
    pub extra_hidden_sockets: &'a [PathBuf],
}

impl VaultFencePolicy {
    /// The policy for one session of a host.
    pub fn for_host(inputs: &FenceInputs<'_>) -> Result<Self, FenceRefusal> {
        if inputs
            .data_dirs
            .first()
            .is_none_or(|own| own.found.is_none())
        {
            return Err(FenceRefusal::unsupported(
                "the running host's data folder was not recorded",
            ));
        }
        let in_each = |names: &[&str]| -> Vec<PathBuf> {
            inputs
                .data_dirs
                .iter()
                .flat_map(|dir| names.iter().map(move |name| dir.path.join(name)))
                .collect()
        };
        let mut visible_subdirs = in_each(FENCE_WRITABLE_DIRS);
        visible_subdirs.extend(
            (inputs.thread_dir.iter())
                .flat_map(|dir| FENCE_THREAD_WRITABLE_DIRS.iter().map(|name| dir.join(name))),
        );
        visible_subdirs.extend_from_slice(inputs.session_dirs);
        let mut read_only_subdirs = in_each(FENCE_READ_ONLY_DIRS);
        read_only_subdirs.extend_from_slice(inputs.session_read_only_dirs);

        let mut hidden_sockets: Vec<PathBuf> = inputs
            .runtime_dir
            .iter()
            .flat_map(|dir| FENCE_RUNTIME_NAMES.iter().map(move |name| dir.join(name)))
            .collect();
        hidden_sockets.extend(
            inputs
                .session_bus_address
                .map(session_bus_sockets)
                .unwrap_or_default(),
        );
        let state = inputs
            .state_home
            .map(Path::to_path_buf)
            .or_else(|| inputs.home.map(|home| home.join(".local/state")));
        hidden_sockets.extend(state.map(|state| state.join("herdr-core")));
        hidden_sockets.extend_from_slice(inputs.extra_hidden_sockets);
        hidden_sockets.extend_from_slice(inputs.terminal_folders);

        let policy = Self {
            version: VAULT_FENCE_POLICY_VERSION,
            secret_paths: in_each(FENCE_SECRET_NAMES),
            control_paths: in_each(FENCE_CONTROL_NAMES),
            denied_loopback_ports: inputs.host_ports.to_vec(),
            visible_subdirs,
            read_only_subdirs,
            hidden_sockets,
            read_only_paths: inputs.install_paths.to_vec(),
            host_program: inputs.host_program.to_path_buf(),
            required_folders: inputs.terminal_folders.to_vec(),
            data_dirs: inputs.data_dirs.to_vec(),
        };
        policy.validate()?;
        Ok(policy)
    }

    /// Parse and [Self::validate] a policy. Unknown fields are refused.
    pub fn from_json_slice(bytes: &[u8]) -> Result<Self, FenceRefusal> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(FenceRefusal::unsupported("the policy is too large"));
        }
        let policy: Self = serde_json::from_slice(bytes)
            .map_err(|err| FenceRefusal::unsupported(format!("the policy is not valid: {err}")))?;
        policy.validate()?;
        Ok(policy)
    }

    /// The checks that need no file system.
    pub fn validate(&self) -> Result<(), FenceRefusal> {
        if self.version != VAULT_FENCE_POLICY_VERSION {
            return Err(FenceRefusal::unsupported(format!(
                "policy version {} (expected {VAULT_FENCE_POLICY_VERSION})",
                self.version
            )));
        }
        if self.data_dirs.is_empty() {
            return Err(FenceRefusal::unsupported("the policy names no data folder"));
        }
        if self.read_only_paths.is_empty() {
            return Err(FenceRefusal::unsupported(
                "the policy does not protect the folder of the host",
            ));
        }
        if self.denied_loopback_ports.contains(&0) {
            return Err(FenceRefusal::unsupported("port 0 cannot be denied"));
        }
        if self.required_folders.is_empty() {
            return Err(FenceRefusal::unsupported(
                "the policy names no folder of the terminal socket",
            ));
        }
        if let Some(folder) =
            (self.required_folders.iter()).find(|folder| !self.hidden_sockets.contains(folder))
        {
            return Err(FenceRefusal::unsupported(format!(
                "the required folder {folder:?} is not hidden"
            )));
        }
        let data_dirs: Vec<PathBuf> = (self.data_dirs.iter())
            .flat_map(|dir| [Some(&dir.path), dir.found.as_ref().map(|found| &found.real)])
            .flatten()
            .cloned()
            .collect();
        for (field, entries) in [
            ("data_dirs", self.data_dirs.len()),
            ("denied_loopback_ports", self.denied_loopback_ports.len()),
            ("read_only_paths", self.read_only_paths.len()),
            ("required_folders", self.required_folders.len()),
            ("secret_paths", self.secret_paths.len()),
            ("control_paths", self.control_paths.len()),
            ("visible_subdirs", self.visible_subdirs.len()),
            ("read_only_subdirs", self.read_only_subdirs.len()),
            ("hidden_sockets", self.hidden_sockets.len()),
        ] {
            if entries > MAX_VAULT_FENCE_PATHS {
                return Err(FenceRefusal::unsupported(format!(
                    "{field} has more than {MAX_VAULT_FENCE_PATHS} entries"
                )));
            }
        }
        for (field, paths) in [
            ("data_dirs", &data_dirs),
            ("read_only_paths", &self.read_only_paths),
            ("host_program", &vec![self.host_program.clone()]),
            ("required_folders", &self.required_folders),
            ("secret_paths", &self.secret_paths),
            ("control_paths", &self.control_paths),
            ("visible_subdirs", &self.visible_subdirs),
            ("read_only_subdirs", &self.read_only_subdirs),
            ("hidden_sockets", &self.hidden_sockets),
        ] {
            for path in paths {
                let bytes = path.as_os_str().as_encoded_bytes();
                if bytes.first() != Some(&b'/')
                    || bytes.contains(&0)
                    || path.components().any(|part| part == Component::ParentDir)
                {
                    return Err(FenceRefusal::unsupported(format!(
                        "{field}: {path:?} is not an absolute path without `..`"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Resolve every path and decide what to mount. Both the host and the launcher can call this. The launcher's
    /// answer counts, because paths can change in between.
    #[cfg(unix)]
    pub fn plan(&self) -> Result<FencePlan, FenceRefusal> {
        let homes: Vec<PathBuf> = crate::unix_paths::candidate_home_dirs()
            .into_iter()
            .map(PathBuf::from)
            .collect();
        plan::plan_for_homes(self, &homes)
    }
}

/// The socket files in a D-Bus address list. Abstract sockets have no file.
fn session_bus_sockets(address: &str) -> Vec<PathBuf> {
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

/// What a [FenceMount::Hide] covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiddenKind {
    Folder,
    /// A file or socket.
    File,
    /// A link that leads nowhere. The link itself is covered, so that it cannot be used or replaced.
    Link,
}

/// One step of a [FencePlan]. All paths are resolved, except that a link can be the last part of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceMount {
    /// Put an empty folder over this data folder. It becomes read-only after the last step.
    Cover { path: PathBuf },
    /// Show the original folder again. With `create` the place for it must be made in the cover first.
    Show {
        path: PathBuf,
        read_only: bool,
        create: bool,
    },
    /// Make a link in the cover: the original was a link to a folder outside every data folder.
    Link { path: PathBuf, target: PathBuf },
    /// Put an empty folder or file over this path.
    Hide { path: PathBuf, kind: HiddenKind },
    /// Keep this folder or file as it is and make it read-only.
    Protect { path: PathBuf },
    /// Keep this folder or link in its place: it leads to a path of another step, so whoever renames or
    /// replaces it decides what a later session finds there.
    Pin { path: PathBuf, link: bool },
}

/// A path that existed and must not be reachable afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenPath {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}

/// A [VaultFencePolicy] applied to this file system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencePlan {
    /// In mount order: a folder always comes after the folders above it.
    pub mounts: Vec<FenceMount>,
    /// Checked by the launcher while it mounts and once everything is mounted.
    pub hidden: Vec<HiddenPath>,
    /// Data folders as given and as resolved, where the two differ.
    pub aliases: Vec<(PathBuf, PathBuf)>,
    /// Every hidden path as given and as resolved, existing or not, for rules that follow paths.
    pub denied: Vec<PathBuf>,
    pub denied_loopback_ports: Vec<u16>,
    pub host_program: PathBuf,
}

#[cfg(unix)]
impl FencePlan {
    /// Whether the agent cannot change `path`, which must be resolved: it is read-only or hidden.
    pub fn protects(&self, path: &Path) -> bool {
        matches!(
            plan::deepest_above(&self.mounts, path),
            Some(
                FenceMount::Protect { .. }
                    | FenceMount::Cover { .. }
                    | FenceMount::Hide { .. }
                    | FenceMount::Show {
                        read_only: true,
                        ..
                    }
            )
        )
    }

    /// Refuse when the agent could change `launcher`, which puts up the fence of the next session, or the host.
    pub(crate) fn require_protected(
        &self,
        launcher: io::Result<PathBuf>,
    ) -> Result<(), FenceRefusal> {
        let launcher = launcher
            .and_then(|path| paths::real_path(&path))
            .map_err(|err| FenceRefusal::unsupported(format!("the launcher's own path: {err}")))?;
        let host = paths::real_path(&self.host_program)
            .map_err(|err| FenceRefusal::unsupported(format!("the host's own path: {err}")))?;
        for (what, program) in [("launcher", &launcher), ("host", &host)] {
            if !self.protects(program) {
                return Err(FenceRefusal::unsupported(format!(
                    "the policy leaves the {what} {program:?} writable"
                )));
            }
            plan::check_program_names(self, program)?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[path = "vault_fence_planted_tests.rs"]
mod planted_tests;
#[cfg(all(test, unix))]
#[path = "vault_fence_tests.rs"]
mod tests;
