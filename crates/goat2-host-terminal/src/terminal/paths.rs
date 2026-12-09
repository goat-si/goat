//! Where this machine's herdr-core listens and which `hc` program starts it.
//!
//! Socket rules ported from herdr-core `crates/herdr-core/src/paths.rs` + `platform/unix.rs` +
//! `platform/windows.rs` @v0.1.22 (Apache-2.0):
//! - Session: `HC_SESSION` trimmed & non-empty, else `default`.
//! - `HC_SOCKET` (non-empty) always wins.
//! - Top-level `socket` in `herdr-core/config.toml` under `XDG_CONFIG_HOME`, else on Unix
//!   `<home>/.config`, or on Windows `APPDATA`, else `<USERPROFILE>\AppData\Roaming` (fallback
//!   `C:\AppData\Roaming`).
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
        return PathBuf::from(socket);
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
    if let Some(socket) = std::fs::read_to_string(&config)
        .ok()
        .and_then(|text| config_socket(&text))
    {
        return PathBuf::from(socket);
    }
    if windows {
        let user: String = non_empty("USERNAME")
            .and_then(|s| s.into_string().ok())
            .map(|s| s.chars().filter(char::is_ascii_alphanumeric).collect())
            .unwrap_or_default();
        return PathBuf::from(format!(r"\\.\pipe\herdr-core-{user}-{session}.sock"));
    }
    let state = non_empty("XDG_STATE_HOME")
        .map_or_else(|| home.join(".local/state"), PathBuf::from)
        .join("herdr-core")
        .join(&session);
    let run = non_empty("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(format!("/run/user/{uid}"))).filter(|p| p.is_dir()));
    run.map_or(state, |run| run.join("herdr-core"))
        .join(format!("{session}.sock"))
}

/// The top-level `socket` key of a herdr-core config.toml. A config that does not parse is ignored, as
/// herdr-core ignores it for the endpoint (`config::load(..).ok()`).
fn config_socket(text: &str) -> Option<String> {
    let table: toml::Table = toml::from_str(text).ok()?;
    table.get("socket")?.as_str().map(str::to_string)
}

/// The `hc` program: `GOAT2_HC_BIN`, else the one bundled with GOAT 2 (beside `goat2-host`, in
/// `resources/bin`, in the app's `Contents/Resources/bin`, or in `bin`), else `hc` / `herdr-core`
/// on PATH.
pub fn hc_program(env: &dyn Env, exe: Option<&Path>) -> Option<PathBuf> {
    hc_program_for(env, exe, cfg!(windows))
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
        // caller knows the core moved on. A folder that cannot hold hard links keeps no copy.
        if std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_file()) {
            kept = std::fs::hard_link(&target, &previous).is_ok();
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
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MapEnv(HashMap<&'static str, String>);
    impl Env for MapEnv {
        fn var(&self, name: &str) -> Option<OsString> {
            self.0.get(name).map(OsString::from)
        }
    }

    #[test]
    fn socket_follows_hc_rules() {
        let home = Path::new("/nonexistent-home");
        let env = |pairs: &[(&'static str, &str)]| {
            MapEnv(pairs.iter().map(|(k, v)| (*k, v.to_string())).collect())
        };
        // uid 4294967295 has no /run/user dir, so the state dir is used.
        assert_eq!(
            core_socket_for(&env(&[]), home, u32::MAX, false),
            PathBuf::from("/nonexistent-home/.local/state/herdr-core/default/default.sock")
        );
        assert_eq!(
            core_socket_for(
                &env(&[("HC_SESSION", "dev"), ("XDG_STATE_HOME", "/s")]),
                home,
                u32::MAX,
                false
            ),
            PathBuf::from("/s/herdr-core/dev/dev.sock")
        );
        assert_eq!(
            core_socket_for(&env(&[("XDG_RUNTIME_DIR", "/r")]), home, u32::MAX, false),
            PathBuf::from("/r/herdr-core/default.sock")
        );
        assert_eq!(
            core_socket_for(
                &env(&[("HC_SOCKET", "/x.sock"), ("XDG_RUNTIME_DIR", "/r")]),
                home,
                u32::MAX,
                false
            ),
            PathBuf::from("/x.sock")
        );
    }

    #[test]
    fn config_socket_reads_only_the_top_level_key() {
        assert_eq!(
            config_socket("shell = [\"nu\"]\nsocket = \"/tmp/a.sock\"\n"),
            Some("/tmp/a.sock".into())
        );
        assert_eq!(
            config_socket("socket = '/tmp/b.sock'"),
            Some("/tmp/b.sock".into())
        );
        assert_eq!(config_socket("[machines]\nsocket = \"/no\""), None);
        assert_eq!(config_socket("sockets = 1\nnotes_quiet = 3"), None);
        assert_eq!(
            config_socket("\"socket\" = \"/tmp/q.sock\""),
            Some("/tmp/q.sock".into())
        );
        assert_eq!(
            config_socket("socket = \"C:\\\\x\\\\y\""),
            Some("C:\\x\\y".into())
        );
        assert_eq!(config_socket("socket = \"/a\" # note\nshell = ["), None);
    }

    #[cfg(unix)]
    #[test]
    fn stable_hc_copies_the_bundled_hc_and_replaces_it_only_by_rename_when_it_differs() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let bundled = dir.path().join("hc");
        std::fs::write(&bundled, b"hc build one").unwrap();

        let first = stable_hc(&bundled, &data).unwrap();
        assert!(!first.replaced());
        let stable = first.program;
        let canonical = std::fs::canonicalize(&data).unwrap();
        assert_eq!(stable, canonical.join("bin").join("hc"));
        assert_eq!(std::fs::read(&stable).unwrap(), b"hc build one");
        assert_eq!(std::fs::metadata(&stable).unwrap().mode() & 0o777, 0o755);
        assert!(is_stable_hc(&stable, &data));
        assert!(!is_stable_hc(&bundled, &data));

        // Same bytes: the file a running core was started from stays the same file.
        let inode = std::fs::metadata(&stable).unwrap().ino();
        let same = stable_hc(&bundled, &data).unwrap();
        assert!(!same.replaced());
        assert_eq!(same.program, stable);
        assert_eq!(std::fs::metadata(&stable).unwrap().ino(), inode);

        // New bytes: moved over the old path in one rename; nothing staged is left behind.
        std::fs::write(&bundled, b"hc build two").unwrap();
        std::fs::write(
            canonical
                .join("bin")
                .join(".hc.0123456789abcdef0123456789abcdef"),
            b"x",
        )
        .unwrap();
        std::fs::write(canonical.join("bin").join(".hc.notes"), b"kept").unwrap();
        let next = stable_hc(&bundled, &data).unwrap();
        assert_eq!(next.program, stable);
        assert_eq!(std::fs::read(&stable).unwrap(), b"hc build two");
        assert_ne!(std::fs::metadata(&stable).unwrap().ino(), inode);
        // The replaced file stays (same inode) until the caller knows the core moved on.
        let previous = canonical.join("bin").join(".hc.prev");
        assert!(next.replaced());
        assert_eq!(std::fs::metadata(&previous).unwrap().ino(), inode);
        next.keep();
        let mut names: Vec<_> = std::fs::read_dir(canonical.join("bin"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [".hc.notes", "hc"]);

        // A data dir that cannot be read keeps the bundled hc (the caller falls back).
        assert!(stable_hc(&bundled, &dir.path().join("missing")).is_err());
    }

    /// #4766: a restart that failed while the old core still runs puts the old file back, the same
    /// inode (macOS names a build by `dev:ino:mtime:size`), so that core keeps starting holders of its
    /// own build; a crashed run's leftover is cleared by the next staging.
    #[cfg(unix)]
    #[test]
    fn a_restored_stable_hc_is_the_replaced_file_again() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let bundled = dir.path().join("hc");
        std::fs::write(&bundled, b"hc build one").unwrap();
        let stable = stable_hc(&bundled, &data).unwrap().program;
        let before = std::fs::metadata(&stable).unwrap();

        std::fs::write(&bundled, b"hc build two").unwrap();
        let next = stable_hc(&bundled, &data).unwrap();
        assert_eq!(std::fs::read(&stable).unwrap(), b"hc build two");
        next.restore().unwrap();
        let after = std::fs::metadata(&stable).unwrap();
        assert_eq!(std::fs::read(&stable).unwrap(), b"hc build one");
        assert_eq!(
            (after.dev(), after.ino(), after.mtime(), after.len()),
            (before.dev(), before.ino(), before.mtime(), before.len())
        );
        assert!(!stable.with_file_name(".hc.prev").exists());

        // A run that crashed before keep or restore left the link: the next staging clears it.
        let crashed = stable_hc(&bundled, &data).unwrap();
        drop(crashed);
        assert!(stable.with_file_name(".hc.prev").exists());
        std::fs::write(&bundled, b"hc build three").unwrap();
        let third = stable_hc(&bundled, &data).unwrap();
        assert_eq!(
            std::fs::read(stable.with_file_name(".hc.prev")).unwrap(),
            b"hc build two"
        );
        third.keep();
        assert!(!stable.with_file_name(".hc.prev").exists());
    }

    /// #4766 (Windows layout, run everywhere): the core runs from a build folder in the data dir
    /// holding hc.exe and the conpty tree; a new build gets a new folder, the old one goes once its
    /// hc.exe can be deleted, and a folder whose hc.exe cannot be deleted (it runs) stays whole.
    #[test]
    fn versioned_hc_copies_hc_and_conpty_into_one_folder_per_build() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let install = dir.path().join("install").join("resources").join("bin");
        std::fs::create_dir_all(install.join("conpty").join("x64")).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let bundled = install.join("hc.exe");
        std::fs::write(&bundled, b"hc one").unwrap();
        std::fs::write(install.join("conpty").join("conpty.dll"), b"dll one").unwrap();
        std::fs::write(
            install.join("conpty").join("x64").join("OpenConsole.exe"),
            b"console one",
        )
        .unwrap();

        let first = versioned_hc(&bundled, &data).unwrap();
        let build = first.program.parent().unwrap().to_path_buf();
        assert_eq!(build.parent().unwrap(), data.join("bin").join("hc"));
        assert!(is_build_id(&build.file_name().unwrap().to_string_lossy()));
        assert_eq!(std::fs::read(&first.program).unwrap(), b"hc one");
        assert_eq!(
            std::fs::read(build.join("conpty").join("x64").join("OpenConsole.exe")).unwrap(),
            b"console one"
        );
        assert!(!first.replaced());
        first.keep();
        // Same files: the same folder, nothing copied again.
        assert_eq!(
            versioned_hc(&bundled, &data).unwrap().program.parent(),
            Some(build.as_path())
        );

        // A changed conpty file is another build.
        std::fs::write(install.join("conpty").join("conpty.dll"), b"dll two").unwrap();
        let second = versioned_hc(&bundled, &data).unwrap();
        let build_two = second.program.parent().unwrap().to_path_buf();
        assert_ne!(build_two, build);
        assert!(
            build.join("hc.exe").exists(),
            "nothing removed before the start is known"
        );
        std::fs::create_dir(data.join("bin").join("hc").join(".stage-leftover")).unwrap();
        second.keep();
        assert!(!build.exists());
        assert!(!data.join("bin").join("hc").join(".stage-leftover").exists());
        assert!(build_two.join("hc.exe").exists());

        // A folder another build runs from (its hc.exe cannot be deleted) is left whole.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&bundled, b"hc three").unwrap();
            let third = versioned_hc(&bundled, &data).unwrap();
            std::fs::set_permissions(&build_two, std::fs::Permissions::from_mode(0o555)).unwrap();
            third.keep();
            std::fs::set_permissions(&build_two, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(build_two.join("hc.exe").exists());
            assert!(build_two.join("conpty").join("conpty.dll").exists());
        }

        // A folder of a build's name with other bytes is refused.
        let tampered = versioned_hc(&bundled, &data).unwrap().program;
        std::fs::write(&tampered, b"other").unwrap();
        assert!(versioned_hc(&bundled, &data).is_err());
    }

    #[test]
    fn only_the_bundled_hc_counts_as_bundled() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("goat2-host");
        let bundled = dir.path().join("hc");
        std::fs::write(&bundled, b"").unwrap();
        let path_dir = dir.path().join("path-bin");
        std::fs::create_dir(&path_dir).unwrap();
        let path_hc = path_dir.join("hc");
        std::fs::write(&path_hc, b"").unwrap();
        let env = |pairs: &[(&'static str, String)]| {
            MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
        };
        let path_env = env(&[("PATH", path_dir.to_string_lossy().into_owned())]);
        assert!(is_bundled_hc(&path_env, Some(&exe), &bundled));
        assert!(!is_bundled_hc(&path_env, Some(&exe), &path_hc));
        assert!(!is_bundled_hc(&path_env, None, &path_hc));
        let custom = env(&[("GOAT2_HC_BIN", bundled.to_string_lossy().into_owned())]);
        assert!(!is_bundled_hc(&custom, Some(&exe), &bundled));
    }

    #[test]
    fn hc_program_resolves_windows_and_unix_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let app_bin = dir.path().join("app/Contents/MacOS");
        let resources_bin = dir.path().join("app/Contents/Resources/bin");
        let nested_bin = app_bin.join("bin");
        let path_dir = dir.path().join("path-bin");
        std::fs::create_dir_all(&app_bin).unwrap();
        std::fs::create_dir_all(&resources_bin).unwrap();
        std::fs::create_dir_all(&nested_bin).unwrap();
        std::fs::create_dir_all(&path_dir).unwrap();
        let exe = app_bin.join("goat2-host");
        let env = |pairs: &[(&'static str, String)]| {
            MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
        };

        // GOAT2_HC_BIN always wins.
        assert_eq!(
            hc_program_for(
                &env(&[("GOAT2_HC_BIN", "/custom/hc.exe".into())]),
                Some(&exe),
                true,
            ),
            Some(PathBuf::from("/custom/hc.exe"))
        );

        // PATH lookup on Windows prefers hc.exe, then herdr-core.exe, while Unix ignores .exe.
        let path_hc = path_dir.join("hc");
        let path_herdr_exe = path_dir.join("herdr-core.exe");
        std::fs::write(&path_hc, b"").unwrap();
        std::fs::write(&path_herdr_exe, b"").unwrap();
        let path_env = env(&[("PATH", path_dir.to_string_lossy().into_owned())]);
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(path_herdr_exe)
        );
        assert_eq!(hc_program_for(&path_env, Some(&exe), false), Some(path_hc));

        let path_hc_exe = path_dir.join("hc.exe");
        std::fs::write(&path_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(path_hc_exe)
        );

        // Bundled candidates beside exe: bin/hc.exe, then ../Resources/bin/hc.exe, then dir/hc.exe.
        let bin_hc_exe = nested_bin.join("hc.exe");
        std::fs::write(&bin_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(bin_hc_exe)
        );

        let res_hc_exe = app_bin.join("../Resources/bin/hc.exe");
        std::fs::write(&res_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(res_hc_exe)
        );

        let sibling_hc_exe = app_bin.join("hc.exe");
        let sibling_hc = app_bin.join("hc");
        std::fs::write(&sibling_hc, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), false),
            Some(sibling_hc)
        );
        std::fs::write(&sibling_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&exe), true),
            Some(sibling_hc_exe)
        );

        // Windows desktop release layout: <app>/goat2-host.exe with <app>/resources/bin/hc.exe.
        let win_app = dir.path().join("win-app");
        let win_resources_bin = win_app.join("resources").join("bin");
        std::fs::create_dir_all(&win_resources_bin).unwrap();
        let win_exe = win_app.join("goat2-host.exe");
        let win_res_hc_exe = win_resources_bin.join("hc.exe");
        std::fs::write(&win_res_hc_exe, b"").unwrap();
        assert_eq!(
            hc_program_for(&path_env, Some(&win_exe), true),
            Some(win_res_hc_exe)
        );
    }

    #[test]
    fn windows_socket_follows_herdr_core_v0122_rules() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let env = |pairs: &[(&'static str, String)]| {
            MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
        };

        // 1. Default pipe with USERNAME filtered to ASCII alphanumerics + trimmed HC_SESSION.
        assert_eq!(
            core_socket_for(
                &env(&[("USERNAME", "Alice_O.1-dev!".into())]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\herdr-core-AliceO1dev-default.sock")
        );
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("USERNAME", "bob-99".into()),
                    ("HC_SESSION", "  work  ".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\herdr-core-bob99-work.sock")
        );
        // Unset USERNAME and whitespace-only HC_SESSION fall back cleanly.
        assert_eq!(
            core_socket_for(&env(&[("HC_SESSION", "   ".into())]), &home, u32::MAX, true,),
            PathBuf::from(r"\\.\pipe\herdr-core--default.sock")
        );

        // 2. HC_SOCKET overrides config.toml and default pipe (empty HC_SOCKET is ignored).
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("HC_SOCKET", r"\\.\pipe\custom-hc.sock".into()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\custom-hc.sock")
        );
        assert_eq!(
            core_socket_for(
                &env(&[("HC_SOCKET", String::new()), ("USERNAME", "alice".into())]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\herdr-core-alice-default.sock")
        );

        // 3. config.toml resolution order: XDG_CONFIG_HOME > APPDATA > USERPROFILE/AppData/Roaming.
        let userprofile = dir.path().join("profile");
        let up_cfg_dir = userprofile
            .join("AppData")
            .join("Roaming")
            .join("herdr-core");
        std::fs::create_dir_all(&up_cfg_dir).unwrap();
        std::fs::write(
            up_cfg_dir.join("config.toml"),
            "socket = '\\\\.\\pipe\\from-userprofile.sock'\n",
        )
        .unwrap();
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\from-userprofile.sock")
        );

        let appdata = dir.path().join("appdata");
        let ad_cfg_dir = appdata.join("herdr-core");
        std::fs::create_dir_all(&ad_cfg_dir).unwrap();
        std::fs::write(
            ad_cfg_dir.join("config.toml"),
            "socket = '\\\\.\\pipe\\from-appdata.sock'\n",
        )
        .unwrap();
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("APPDATA", appdata.to_string_lossy().into_owned()),
                    ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\from-appdata.sock")
        );

        let xdg = dir.path().join("xdg");
        let xdg_cfg_dir = xdg.join("herdr-core");
        std::fs::create_dir_all(&xdg_cfg_dir).unwrap();
        std::fs::write(
            xdg_cfg_dir.join("config.toml"),
            "socket = '\\\\.\\pipe\\from-xdg.sock'\n",
        )
        .unwrap();
        assert_eq!(
            core_socket_for(
                &env(&[
                    ("XDG_CONFIG_HOME", xdg.to_string_lossy().into_owned()),
                    ("APPDATA", appdata.to_string_lossy().into_owned()),
                    ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                    ("USERNAME", "alice".into()),
                ]),
                &home,
                u32::MAX,
                true,
            ),
            PathBuf::from(r"\\.\pipe\from-xdg.sock")
        );
    }
}
