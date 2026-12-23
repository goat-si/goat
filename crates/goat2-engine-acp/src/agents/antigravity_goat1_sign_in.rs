//! One-time adoption of the GOAT 1 Antigravity sign-in into GOAT 2's private profile.
//!
//! GOAT 1 and GOAT 2 both run `agy` with a private profile per provider instance, keyed by the
//! SHA-256 of the instance id (v1 `resolveAntigravityInstanceDirectories`,
//! `apps/server/src/provider/antigravityAuthSupport.ts:190-200` @ `916b5ccc1`; here
//! [super::antigravity_auth::instance_directories]). The runtime keeps its sign-in in that profile
//! only: v1 points `GEMINI_HOME` at the profile and forces file storage
//! (`AGY_ACP_FORCE_FILE_STORAGE`, antigravityAuthSupport.ts:234-238) and links nothing but skills
//! and rule files from `~/.gemini` (:496-509), so there is no fallback to the person's own agy
//! sign-in. The sign-in files are the profile's `antigravity-acp/antigravity-oauth-token` (agy
//! CLI) and `antigravity-acp/acp_token.json` (the older ACP harness), the pair v1 reads as the
//! profile's account (`antigravityUsageLimits.ts:228-233`). GOAT 1's homes are an explicit
//! `GOAT_HOME`, `~/.goat` (the headless server), `~/.goat/desktop`, `~/.goat/desktop-nightly` and
//! the legacy `~/.t3` (`otherGoatHomes.ts:18-33`), each keeping its state in `userdata`
//! (`config.ts:149-152`).
//!
//! GOAT 2 reads none of them, so a person signed in to Antigravity in GOAT 1 was asked to sign in
//! again. [adopt] copies GOAT 1's sign-in once per profile, holding an exclusive lock on the
//! profile's [LOCK] so concurrent factories cannot interleave:
//! - only when the GOAT 2 profile holds neither sign-in file (an existing file is never replaced);
//! - exactly one file: the GOAT 1 sign-in file of the same instance that changed last, so two
//!   accounts are never mixed and a half-copied pair cannot exist;
//! - nothing below a GOAT 1 home may be a link (`userdata/providers/antigravity/<key>/
//!   antigravity-acp/<file>`), the GOAT 2 profile folder may not be one either, and the file is a
//!   regular file of at most 64 KiB, opened without following a link;
//! - written 0600 through a private temp file and a hard link, so a partial file never appears;
//! - never logged: callers log fixed messages, never paths or contents.
//!
//! [MARKER] records that the check ran, whatever it found, so a later GOAT 2 sign-out (agy's ACP
//! `logout` removes the file) is not undone by copying GOAT 1's sign-in again. Only a missing
//! file or a rejected file type counts as "no GOAT 1 sign-in"; any other error returns before the
//! marker, so the next start tries again. The adoption runs before the profile's first session
//! (factory build, or an instance home's first session); agy's own sign-in and sign-out do not
//! take [LOCK].

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The profile's sign-in files, under `antigravity-acp` (v1 antigravityUsageLimits.ts:228-233,
/// extended for `agy 1.5.30+` unified token storage).
pub const SIGN_IN_FILES: [&str; 3] = [
    "antigravity-oauth-token-unified",
    "antigravity-oauth-token",
    "acp_token.json",
];
/// Written into the GOAT 2 profile's `antigravity-acp` once the adoption check has run.
pub const MARKER: &str = "goat1-sign-in-checked";
/// Held (exclusively) in the GOAT 2 profile's `antigravity-acp` while the check runs.
pub const LOCK: &str = ".goat1-sign-in.lock";
/// A sign-in file is a few hundred bytes; anything larger is not one.
const MAX_SIGN_IN_BYTES: u64 = 64 * 1024;

/// What [adopt] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adoption {
    /// The check already ran for this profile.
    AlreadyChecked,
    /// The GOAT 2 profile has its own sign-in; nothing was copied.
    AlreadySignedIn,
    /// No GOAT 1 profile of this instance holds a usable sign-in.
    NoGoat1SignIn,
    /// GOAT 1's newest sign-in file was copied.
    Adopted,
}

/// v1 `otherGoatHomes.ts:18-33`: an explicit `GOAT_HOME` (absolute), then the headless server, the
/// desktop app, the nightly desktop app and the legacy home under the person's home, without
/// repeats.
pub fn goat1_homes(user_home: &Path, goat_home: Option<&str>) -> Vec<PathBuf> {
    let goat = user_home.join(".goat");
    let explicit = goat_home
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let mut homes: Vec<PathBuf> = Vec::new();
    for home in explicit.into_iter().chain([
        goat.clone(),
        goat.join("desktop"),
        goat.join("desktop-nightly"),
        user_home.join(".t3"),
    ]) {
        if !homes.contains(&home) {
            homes.push(home);
        }
    }
    homes
}

/// The folders from a GOAT 1 home down to its profile's `antigravity-acp` for the instance `key`
/// ([super::antigravity_auth::instance_key]); the last one holds the sign-in files.
fn profile_chain(goat1_home: &Path, key: &str) -> [PathBuf; 5] {
    let userdata = goat1_home.join("userdata");
    let providers = userdata.join("providers");
    let antigravity = providers.join("antigravity");
    let profile = antigravity.join(key);
    let acp = profile.join("antigravity-acp");
    [userdata, providers, antigravity, profile, acp]
}

/// The `antigravity-acp` folders of the GOAT 1 profiles for `key`, in [goat1_homes] order.
pub fn goat1_acp_directories(goat1_homes: &[PathBuf], key: &str) -> Vec<PathBuf> {
    goat1_homes
        .iter()
        .map(|home| {
            let [.., acp] = profile_chain(home, key);
            acp
        })
        .collect()
}

/// A missing path, or one whose parent is not a folder: absence, never an error.
fn absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// Copy GOAT 1's Antigravity sign-in for the instance `key` into the GOAT 2 profile folder
/// `acp_directory` (which must exist) once; see the module docs. An error leaves no marker, so the
/// next start tries again.
pub fn adopt(
    acp_directory: &Path,
    goat1_homes: &[PathBuf],
    key: &str,
) -> std::io::Result<Adoption> {
    for folder in [Some(acp_directory), acp_directory.parent()]
        .into_iter()
        .flatten()
    {
        let meta = std::fs::symlink_metadata(folder)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(std::io::Error::other(
                "the Antigravity profile folder is not a folder",
            ));
        }
    }
    let lock = open_private(&acp_directory.join(LOCK), false)?;
    lock.lock()?;
    if std::fs::symlink_metadata(acp_directory.join(MARKER)).is_ok() {
        return Ok(Adoption::AlreadyChecked);
    }
    let adoption = adopt_locked(acp_directory, goat1_homes, key)?;
    write_new_private(acp_directory, MARKER, b"1\n")?;
    Ok(adoption)
}

fn adopt_locked(
    acp_directory: &Path,
    goat1_homes: &[PathBuf],
    key: &str,
) -> std::io::Result<Adoption> {
    for name in SIGN_IN_FILES {
        match std::fs::symlink_metadata(acp_directory.join(name)) {
            Ok(_) => return Ok(Adoption::AlreadySignedIn),
            Err(error) if absent(&error) => {}
            Err(error) => return Err(error),
        }
    }
    let Some((source, name)) = newest_goat1_sign_in(goat1_homes, key)? else {
        return Ok(Adoption::NoGoat1SignIn);
    };
    let Some(bytes) = read_sign_in_file(&source)? else {
        // It changed between the scan and the read: try again on the next start.
        return Err(std::io::Error::other(
            "the GOAT 1 sign-in changed while it was read",
        ));
    };
    if write_new_private(acp_directory, name, &bytes)? {
        Ok(Adoption::Adopted)
    } else {
        Ok(Adoption::AlreadySignedIn)
    }
}

/// The GOAT 1 sign-in file of instance `key` that changed last (the first in home order on a tie)
/// and its name. None: no GOAT 1 profile holds one. Errors other than absence are returned.
fn newest_goat1_sign_in(
    goat1_homes: &[PathBuf],
    key: &str,
) -> std::io::Result<Option<(PathBuf, &'static str)>> {
    let mut newest: Option<(SystemTime, PathBuf, &'static str)> = None;
    'homes: for home in goat1_homes {
        let chain = profile_chain(home, key);
        for folder in &chain {
            match std::fs::symlink_metadata(folder) {
                // A link or a file below the GOAT 1 home: not a GOAT 1 profile.
                Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => continue 'homes,
                Ok(_) => {}
                Err(error) if absent(&error) => continue 'homes,
                Err(error) => return Err(error),
            }
        }
        let [.., acp] = &chain;
        for name in SIGN_IN_FILES {
            let path = acp.join(name);
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if absent(&error) => continue,
                Err(error) => return Err(error),
            };
            if !meta.file_type().is_file() || !(1..=MAX_SIGN_IN_BYTES).contains(&meta.len()) {
                continue;
            }
            let changed = meta.modified()?;
            if newest.as_ref().is_none_or(|(time, _, _)| changed > *time) {
                newest = Some((changed, path, name));
            }
        }
    }
    Ok(newest.map(|(_, path, name)| (path, name)))
}

/// The sign-in file at `path`, opened without following a link (and without blocking on a FIFO),
/// when it is a regular file of 1..=64 KiB. None: absent or not a sign-in file.
fn read_sign_in_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened itself and then rejected below.
        options.custom_flags(0x0020_0000);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if absent(&error) => return Ok(None),
        // ELOOP: the name is a link, which is not followed.
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => return Ok(None),
        Err(error) => return Err(error),
    };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() || !(1..=MAX_SIGN_IN_BYTES).contains(&meta.len()) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_SIGN_IN_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_SIGN_IN_BYTES {
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// `path` opened for writing, 0600 on Unix, never through a link; `create_new` refuses an
/// existing name.
fn open_private(path: &Path, create_new: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.write(true);
    if create_new {
        options.create_new(true);
    } else {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// Write `bytes` to `directory/name` (0600 on Unix) only when nothing is there: a private temp
/// file is written and synced, then hard-linked into place, which fails rather than replace an
/// existing file. False: something was already there.
fn write_new_private(directory: &Path, name: &str, bytes: &[u8]) -> std::io::Result<bool> {
    let temp = directory.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = open_private(&temp, true).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let linked = written.and_then(|()| std::fs::hard_link(&temp, directory.join(name)));
    let _ = std::fs::remove_file(&temp);
    match linked {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "antigravity_goat1_sign_in_tests.rs"]
mod tests;
