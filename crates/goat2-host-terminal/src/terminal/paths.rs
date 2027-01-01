//! Where this machine's herdr-core listens and which `hc` program starts it.
//!
//! Socket rules ported from herdr-core `crates/herdr-core/src/paths.rs` + `platform/unix.rs` +
//! `platform/windows.rs` @v0.1.22 (Apache-2.0):
//! - Session: `HC_SESSION` trimmed & non-empty, else `default`.
//! - `HC_SOCKET` (non-empty) always wins.
//! - Top-level `socket` in `herdr-core/config.toml` under `XDG_CONFIG_HOME`, else on Unix
//!   `<home>/.config`, or on Windows `APPDATA`, else `<USERPROFILE>\AppData\Roaming` (fallback
//!   `C:\AppData\Roaming`). GOAT differs here on Unix: it follows the key only to a socket in one of the two
//!   `herdr-core` folders below, because an agent can write the file and the Vault fence hides only those folders.
//! - Default Unix socket: `<runtime>/<session>.sock` where runtime is `$XDG_RUNTIME_DIR/herdr-core`,
//!   then `/run/user/<uid>/herdr-core` when that directory exists, then the session's state directory
//!   `($XDG_STATE_HOME | ~/.local/state)/herdr-core/<session>`.
//! - Default Windows named pipe: `\\.\pipe\herdr-core-<user>-<session>.sock` where `<user>` is
//!   `USERNAME` filtered to ASCII alphanumerics (empty when unset).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment the rules read, injectable for tests.
pub trait Env {
    fn var(&self, name: &str) -> Option<OsString>;
}

pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn var(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name).filter(|v| !v.is_empty())
    }
}

/// The client socket of the core the given environment selects.
pub fn core_socket(env: &dyn Env, home: &Path, uid: u32) -> PathBuf {
    core_socket_for(env, home, uid, cfg!(windows))
}

fn core_socket_for(env: &dyn Env, home: &Path, uid: u32, windows: bool) -> PathBuf {
    let non_empty = |name: &str| env.var(name).filter(|v| !v.is_empty());
    let session = non_empty("HC_SESSION")
        .and_then(|s| s.into_string().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".into());
    if let Some(socket) = non_empty("HC_SOCKET") {
        let candidate = PathBuf::from(socket);
        if !windows || local_windows_pipe_name(&candidate).is_some() {
            return candidate;
        }
        tracing::warn!(
            target: "goat2_host_terminal::terminal::service",
            "HC_SOCKET is not a local Windows named pipe and is not used"
        );
        return default_windows_pipe(env, &session);
    }
    let config = if windows {
        non_empty("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| non_empty("APPDATA").map(PathBuf::from))
            .or_else(|| {
                non_empty("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
            })
            .unwrap_or_else(|| PathBuf::from(r"C:\AppData\Roaming"))
            .join("herdr-core")
            .join("config.toml")
    } else {
        non_empty("XDG_CONFIG_HOME")
            .map_or_else(|| home.join(".config"), PathBuf::from)
            .join("herdr-core")
            .join("config.toml")
    };
    let configured = (std::fs::read_to_string(&config).ok())
        .and_then(|text| config_socket(&text))
        .map(PathBuf::from);
    if windows {
        if let Some(socket) = configured {
            if is_safe_windows_herdr_pipe(&socket) {
                return socket;
            }
            tracing::warn!(
                target: "goat2_host_terminal::terminal::service",
                "the socket in herdr-core's config.toml is not a local herdr-core named pipe and is not used"
            );
        }
        return default_windows_pipe(env, &session);
    }
    let state = non_empty("XDG_STATE_HOME")
        .map_or_else(|| home.join(".local/state"), PathBuf::from)
        .join("herdr-core");
    let run = non_empty("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(format!("/run/user/{uid}"))).filter(|p| p.is_dir()))
        .map(|run| run.join("herdr-core"));
    if let Some(socket) = configured {
        if (run.iter().chain([&state])).any(|folder| is_plain_path_in(&socket, folder)) {
            return socket;
        }
        tracing::warn!(target: "goat2_host_terminal::terminal::service", "the socket in herdr-core's config.toml lies outside its own folders and is not used");
    }
    run.unwrap_or_else(|| state.join(&session))
        .join(format!("{session}.sock"))
}

/// Extracts `<name>` from a strictly local Windows named pipe path `\\.\pipe\<name>`, rejecting
/// remote UNC paths (`\\host\pipe\...`, `\\?\UNC\...`, `//host/...`), subpaths, traversal (`..`),
/// control characters, or overly long names.
fn local_windows_pipe_name(socket: &Path) -> Option<&str> {
    let s = socket.to_str()?;
    let prefix = s.as_bytes().get(..9)?;
    if !prefix.eq_ignore_ascii_case(br"\\.\pipe\") {
        return None;
    }
    let name = s.get(9..)?;
    if name.is_empty()
        || name.len() > 240
        || name.contains("..")
        || name.starts_with('.')
        || name.ends_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(name)
}

/// Whether `socket` is a local Windows named pipe under `\\.\pipe\herdr-core-<safe_name>` (never a
/// remote UNC pipe that leaks NTLMv2 over SMB or an unrelated local service pipe).
pub fn is_safe_windows_herdr_pipe(socket: &Path) -> bool {
    local_windows_pipe_name(socket)
        .and_then(|name| name.strip_prefix("herdr-core-"))
        .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('.') && !rest.ends_with('.'))
}

fn default_windows_pipe(env: &dyn Env, session: &str) -> PathBuf {
    let user: String = env
        .var("USERNAME")
        .filter(|v| !v.is_empty())
        .and_then(|s| s.into_string().ok())
        .map(|s| s.chars().filter(char::is_ascii_alphanumeric).collect())
        .unwrap_or_default();
    let safe_session = if !session.is_empty()
        && session.len() <= 128
        && !session.contains("..")
        && !session.starts_with('.')
        && !session.ends_with('.')
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        session
    } else {
        "default"
    };
    PathBuf::from(format!(r"\\.\pipe\herdr-core-{user}-{safe_session}.sock"))
}

/// Whether `socket` names something below `folder`, without `..` on the way.
fn is_plain_path_in(socket: &Path, folder: &Path) -> bool {
    socket.strip_prefix(folder).is_ok_and(|rest| {
        let mut parts = rest.components().peekable();
        parts.peek().is_some() && parts.all(|part| matches!(part, std::path::Component::Normal(_)))
    })
}

/// The top-level `socket` key of a herdr-core config.toml. A config that does not parse is ignored, as
/// herdr-core ignores it for the endpoint (`config::load(..).ok()`).
fn config_socket(text: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(text).ok()?;
    table.get("socket")?.as_str().map(str::to_string)
}

/// The `hc` program: `GOAT2_HC_BIN`, else the one bundled with GOAT 2 (beside `goat2-host`, in
/// `resources/bin`, in the app's `Contents/Resources/bin`, or in `bin`), else `hc` / `herdr-core`
/// on PATH. While the Vault fence is on, one that agents can change does not count.
pub fn hc_program(env: &dyn Env, exe: Option<&Path>) -> Option<PathBuf> {
    let program = hc_program_for(env, exe, cfg!(windows))?;
    // It starts every terminal without the fence.
    check_hc(&program)
        .inspect_err(|error| {
            goat2_host_kit::fenced_start::log_refusal("hc", error);
            tracing::warn!(target: "goat2_host_terminal::terminal::service", program = %program.display(), %error, "terminals have no hc");
        })
        .ok()
}

/// `program`, when agents behind the Vault fence cannot change it. Without a fence it always is.
pub fn check_hc(program: &Path) -> std::io::Result<PathBuf> {
    goat2_engine_api::vault_fence::program::find(program, None, None).map(|found| found.path)
}

fn hc_program_for(env: &dyn Env, exe: Option<&Path>, windows: bool) -> Option<PathBuf> {
    if let Some(bin) = env.var("GOAT2_HC_BIN").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(bin));
    }
    let exe_names: &[&str] = if windows { &["hc.exe", "hc"] } else { &["hc"] };
    if let Some(dir) = exe.and_then(Path::parent) {
        for name in exe_names {
            for candidate in [
                dir.join(name),
                dir.join("resources").join("bin").join(name),
                dir.join("../Resources/bin").join(name),
                dir.join("bin").join(name),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let path = env.var("PATH").filter(|v| !v.is_empty())?;
    let path_names: &[&str] = if windows {
        &["hc.exe", "herdr-core.exe", "hc", "herdr-core"]
    } else {
        &["hc", "herdr-core"]
    };
    for name in path_names {
        for dir in goat2_engine_api::path_env::executable_folders(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The folder in a host's data dir that holds the `hc` the host runs (see [stable_hc]).
pub const STABLE_HC_DIR: &str = "bin";

/// Whether `program` is the bundled `hc` [hc_program] picks beside `exe` (never `GOAT2_HC_BIN` or
/// one found on PATH, which the host runs as they are).
pub fn is_bundled_hc(env: &dyn Env, exe: Option<&Path>, program: &Path) -> bool {
    env.var("GOAT2_HC_BIN").filter(|v| !v.is_empty()).is_none()
        && hc_program_for(&NoPath(env), exe, cfg!(windows)).as_deref() == Some(program)
}

/// `env` without PATH: [hc_program_for] then answers only the bundled candidates.
struct NoPath<'a>(&'a dyn Env);

impl Env for NoPath<'_> {
    fn var(&self, name: &str) -> Option<OsString> {
        (name != "PATH").then(|| self.0.var(name)).flatten()
    }
}

/// The `hc` a core starts from, as [stable_hc] or [versioned_hc] staged it, and what to do with the
/// file it replaced once the start or restart is over.
#[derive(Debug)]
pub struct StagedHc {
    pub program: PathBuf,
    /// Unix: a hard link to the file [stable_hc] replaced (same inode, so the identity hc took at
    /// startup, `dev:ino:mtime:size` or the ELF build id, comes back with it).
    previous: Option<PathBuf>,
    /// Windows: the folder of build folders and the one in use ([versioned_hc]).
    builds: Option<(PathBuf, String)>,
}

impl StagedHc {
    /// `program` used as it is (no copy).
    pub fn as_is(program: PathBuf) -> Self {
        Self {
            program,
            previous: None,
            builds: None,
        }
    }

    /// Whether a replaced file is kept for [Self::restore].
    pub fn replaced(&self) -> bool {
        self.previous.is_some()
    }

    /// The core now runs from [Self::program]: drop the replaced file, and on Windows remove the
    /// other build folders nothing runs from ([sweep_builds]).
    pub fn keep(self) {
        if let Some(previous) = &self.previous {
            let _ = std::fs::remove_file(previous);
        }
        if let Some((root, current)) = &self.builds {
            sweep_builds(root, current);
        }
    }

    /// The core that runs is still the one started from the replaced file (its restart failed): put
    /// that file back in one rename, so the holders it starts are of its own build again.
    pub fn restore(self) -> Result<(), String> {
        let Some(previous) = &self.previous else {
            return Ok(());
        };
        std::fs::rename(previous, &self.program).map_err(|e| {
            format!(
                "restore {} from {}: {e}",
                self.program.display(),
                previous.display()
            )
        })
    }
}

/// The name [stable_hc] keeps the replaced `hc` under until the restart is over.
#[cfg(unix)]
const PREVIOUS_HC: &str = ".hc.prev";

/// `<data_dir>/bin/hc`, the `hc` a macOS or Linux host runs, made from the bundled `hc`.
///
/// macOS TCC keys a command-line program's privacy grants (Removable Volumes, Full Disk Access) by its
/// path plus its code signature's designated requirement, and judges a running program by the path
/// its executable has now: a program whose folder is renamed is judged at the new path, one whose file
/// is deleted is refused, one whose file is replaced in place keeps its path
/// (docs/design/macos-tcc-external-volumes.md R1-R4). herdr-core's core and holder outlive the host
/// that started them and own every terminal shell, so they must run from a path no update renames
/// or deletes: not the host's version folder or its stable copy, which updates swap, and on Linux
/// not an AppImage mount or a tarball folder an update unmounts or replaces (#4766). The copy here
/// is replaced only when the bundled `hc` differs, by one rename over the old file, so a running
/// core keeps its path and its grant. The replaced file stays as a hard link ([StagedHc::restore])
/// until the caller knows whether the core moved to the new one.
///
/// Refused (the caller keeps the bundled `hc`) when the data dir is on an external volume: a
/// program there that is its own responsible process waits in dyld on that volume's privacy check.
#[cfg(unix)]
pub fn stable_hc(bundled: &Path, data_dir: &Path) -> Result<StagedHc, String> {
    use std::os::unix::fs::PermissionsExt;
    let data = std::fs::canonicalize(data_dir)
        .map_err(|e| format!("data dir {}: {e}", data_dir.display()))?;
    #[cfg(target_os = "macos")]
    if !on_boot_volume(&data) {
        return Err(format!(
            "data dir {} is not on this Mac's startup disk",
            data.display()
        ));
    }
    let dir = data.join(STABLE_HC_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let target = dir.join("hc");
    if same_content(bundled, &target).map_err(|e| format!("compare {}: {e}", bundled.display()))? {
        return Ok(StagedHc::as_is(target));
    }
    // Copies a crashed earlier run left: only names this function makes (`.hc.` and a simple
    // uuid, or the replaced file), in the folder only this data dir's host writes.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if is_staged_hc(&name) || name == PREVIOUS_HC {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let staged = dir.join(format!(".hc.{}", uuid::Uuid::new_v4().simple()));
    let previous = dir.join(PREVIOUS_HC);
    let mut kept = false;
    let result = (|| {
        std::fs::copy(bundled, &staged)?;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
        if !same_content(bundled, &staged)? {
            return Err(std::io::Error::other(
                "the copy differs from the bundled hc",
            ));
        }
        // The file a running core may have started from stays reachable (same inode) until the
        // caller knows the core moved on; without that link it is not replaced (the caller then
        // runs the bundled hc).
        if std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_file()) {
            std::fs::hard_link(&target, &previous)?;
            kept = true;
        }
        std::fs::rename(&staged, &target)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&staged);
        if kept {
            let _ = std::fs::remove_file(&previous);
        }
        return Err(format!(
            "copy {} to {}: {e}",
            bundled.display(),
            target.display()
        ));
    }
    Ok(StagedHc {
        program: target,
        previous: kept.then_some(previous),
        builds: None,
    })
}

/// The folder under `<data_dir>/bin` that holds [versioned_hc]'s build folders.
pub const VERSIONED_HC_DIR: &str = "hc";

/// `<data_dir>\bin\hc\<id>\hc.exe`, the `hc` a Windows host runs, with the `conpty\` tree that ships
/// beside the bundled `hc.exe` (`conpty.dll`, `x64\OpenConsole.exe`) copied next to it.
///
/// Windows refuses to replace or delete a running executable or a loaded DLL, so a core, its holders
/// and every terminal's `OpenConsole.exe` left running from the app's install folder block the next
/// app update (#4766), and the copy cannot be replaced in place as on Unix. Each build gets its own
/// folder instead, named by `<id>` (FNV-1a 64 of the copied files' names and bytes) and never
/// changed once made; a folder of that name with other bytes is refused. Older folders are removed
/// by [StagedHc::keep] once nothing runs from them ([sweep_builds]).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn versioned_hc(bundled: &Path, data_dir: &Path) -> Result<StagedHc, String> {
    let files = hc_files(bundled)?;
    let id = files_id(&files)?;
    let root = data_dir.join(STABLE_HC_DIR).join(VERSIONED_HC_DIR);
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let dir = root.join(&id);
    let exe = dir.join(
        bundled
            .file_name()
            .ok_or("the bundled hc has no file name")?,
    );
    let same_everywhere = |dir: &Path| -> std::io::Result<bool> {
        for (relative, source) in &files {
            if !same_content(source, &dir.join(relative))? {
                return Ok(false);
            }
        }
        Ok(true)
    };
    let staged_build = || StagedHc {
        program: exe.clone(),
        previous: None,
        builds: Some((root.clone(), id.clone())),
    };
    if dir.exists() {
        return match same_everywhere(&dir) {
            Ok(true) => Ok(staged_build()),
            Ok(false) => Err(format!(
                "{} holds other files than the bundled hc",
                dir.display()
            )),
            Err(e) => Err(format!("compare {}: {e}", dir.display())),
        };
    }
    let staged = root.join(format!(".stage-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        for (relative, source) in &files {
            let to = staged.join(relative);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(source, &to)?;
        }
        if !same_everywhere(&staged)? {
            return Err(std::io::Error::other(
                "the copy differs from the bundled hc",
            ));
        }
        std::fs::rename(&staged, &dir)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staged);
        // Another start made the same folder first: use it when it holds the same files.
        if same_everywhere(&dir).unwrap_or(false) {
            return Ok(staged_build());
        }
        return Err(format!(
            "copy {} to {}: {e}",
            bundled.display(),
            dir.display()
        ));
    }
    Ok(staged_build())
}

/// The bundled `hc` and every regular file under the `conpty` folder beside it, as (path relative
/// to the build folder, source), sorted. Anything else there (a link) is refused.
fn hc_files(bundled: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let name = bundled
        .file_name()
        .ok_or("the bundled hc has no file name")?;
    let mut files = vec![(PathBuf::from(name), bundled.to_path_buf())];
    let Some(beside) = bundled.parent() else {
        return Ok(files);
    };
    let conpty = beside.join("conpty");
    let mut folders = vec![conpty.clone()];
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && folder == conpty => break,
            other => other.map_err(|e| format!("{}: {e}", folder.display()))?,
        };
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", folder.display()))?;
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                let relative = path
                    .strip_prefix(beside)
                    .map_err(|e| format!("{}: {e}", path.display()))?
                    .to_path_buf();
                files.push((relative, path));
            } else {
                return Err(format!("{} is not a regular file", path.display()));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// FNV-1a 64 of each file's relative path (`/`-separated) and bytes, as 16 hex digits.
fn files_id(files: &[(PathBuf, PathBuf)]) -> Result<String, String> {
    use std::io::Read;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    let mut buf = vec![0u8; 1 << 16];
    for (relative, source) in files {
        let name: Vec<String> = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        eat(name.join("/").as_bytes());
        eat(&[0]);
        let mut file =
            std::fs::File::open(source).map_err(|e| format!("{}: {e}", source.display()))?;
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| format!("{}: {e}", source.display()))?;
            if n == 0 {
                break;
            }
            eat(&buf[..n]);
        }
        eat(&[0]);
    }
    Ok(format!("{hash:016x}"))
}

/// Removes the build folders under `root` other than `current` that nothing runs from, and staging
/// folders a crashed run left. A build folder is removed only after its `hc` executable was deleted:
/// Windows refuses that while a core or holder runs it (each runs that same file, and every
/// `OpenConsole.exe` and loaded `conpty.dll` of the folder belongs to one of them), so a folder in
/// use is left whole. Errors leave the folder for the next start.
fn sweep_builds(root: &Path, current: &str) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == current || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let folder = entry.path();
        let staging = name.starts_with(".stage-");
        if !staging && !is_build_id(&name) {
            continue;
        }
        if !staging {
            let gone =
                ["hc.exe", "hc"]
                    .iter()
                    .all(|exe| match std::fs::remove_file(folder.join(exe)) {
                        Ok(()) => true,
                        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                    });
            if !gone {
                continue;
            }
        }
        let _ = std::fs::remove_dir_all(&folder);
    }
}

/// 16 lowercase hex digits: a folder [versioned_hc] made.
fn is_build_id(name: &str) -> bool {
    name.len() == 16
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `path` is on the startup disk's data volume (the same device), whatever symlinks or
/// mount points led there: an external disk, a disk image or a network share is not.
#[cfg(target_os = "macos")]
fn on_boot_volume(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let boot = std::fs::metadata("/System/Volumes/Data").or_else(|_| std::fs::metadata("/"));
    matches!((std::fs::metadata(path), boot), (Ok(a), Ok(b)) if a.dev() == b.dev())
}

/// `.hc.<32 lowercase hex>`: a copy [stable_hc] staged and did not move into place.
#[cfg(unix)]
fn is_staged_hc(name: &str) -> bool {
    name.strip_prefix(".hc.").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Whether `program` is the stable copy [stable_hc] makes for `data_dir`.
#[cfg(unix)]
pub fn is_stable_hc(program: &Path, data_dir: &Path) -> bool {
    std::fs::canonicalize(data_dir).is_ok_and(|data| program == data.join(STABLE_HC_DIR).join("hc"))
}

/// Whether `b` exists as a regular file with exactly `a`'s bytes.
fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let b_meta = match std::fs::symlink_metadata(b) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    if !b_meta.is_file() || std::fs::metadata(a)?.len() != b_meta.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut x, mut y) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y[..1])? == 0);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
