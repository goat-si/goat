//! Reading files other programs own: skills, manifests and settings of harnesses. Nothing here waits
//! on a pipe or a device, follows a link in the last step, or reads without a limit.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use super::skill_approval::fs_ops::is_link_like;

/// Largest manifest or settings file read. A larger one counts as absent: the part before a cut
/// could say something else than the whole.
pub(crate) const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// The start of a file, and whether there was more.
pub(crate) struct BoundedRead {
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
}

/// Reads at most max_bytes of a regular file. Refuses a link, folder, pipe, socket or device, judged
/// on the opened file, so what is at the path cannot be swapped between the check and the read.
pub(crate) fn read_bounded_regular_file(path: &Path, max_bytes: usize) -> io::Result<BoundedRead> {
    let file = open_regular(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > max_bytes;
    bytes.truncate(max_bytes);
    Ok(BoundedRead { bytes, truncated })
}

fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Without O_NONBLOCK, opening a pipe waits for a writer.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if is_link_like(&meta) || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

fn untrusted(path: &Path) -> bool {
    goat2_host_kit::workspace_policy::for_path(path).untrusted_project
}

/// A settings file that is there but could not be read whole or parsed. It may have switched something
/// off, so a caller that takes switches from it switches nothing on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unusable;

/// Reads a settings file in the person's own folders, None when there is none. It may be a link
/// (dotfile managers make them); what it leads to is held to the same rules.
pub(crate) fn read_user_config<T>(
    path: &Path,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, Unusable> {
    if is_absent(path) {
        return Ok(None);
    }
    let real = fs::canonicalize(path).map_err(|_| Unusable)?;
    if untrusted(path) || untrusted(&real) {
        return Err(Unusable);
    }
    parse(&whole_text(&real).ok_or(Unusable)?)
        .map(Some)
        .ok_or(Unusable)
}

/// Reads a manifest inside a workspace, plugin or marketplace, None when there is none. Neither it
/// nor a folder on its way may lead out of boundary.
pub(crate) fn read_confined_config<T>(
    path: &Path,
    boundary: &Path,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, Unusable> {
    if is_absent(path) {
        return Ok(None);
    }
    let folder = path.parent().and_then(|dir| real_within(dir, boundary));
    let (Some(folder), Some(name)) = (folder, path.file_name()) else {
        return Err(Unusable);
    };
    if untrusted(path) || untrusted(&folder) {
        return Err(Unusable);
    }
    parse(&whole_text(&folder.join(name)).ok_or(Unusable)?)
        .map(Some)
        .ok_or(Unusable)
}

/// Whether the system says there is nothing at path. A folder it may not look into is no such answer.
pub(crate) fn is_absent(path: &Path) -> bool {
    let missing = [io::ErrorKind::NotFound, io::ErrorKind::NotADirectory];
    matches!(path.symlink_metadata(), Err(e) if missing.contains(&e.kind()))
}

fn whole_text(path: &Path) -> Option<String> {
    let read = read_bounded_regular_file(path, MAX_CONFIG_BYTES).ok()?;
    if read.truncated {
        return None;
    }
    String::from_utf8(read.bytes).ok()
}

/// The real path of path when it lies in the real boundary.
pub(crate) fn real_within(path: &Path, boundary: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(path).ok()?;
    real.starts_with(fs::canonicalize(boundary).ok()?)
        .then_some(real)
}

/// One folder name taken from a file or an environment: no separator, no .., no control character.
pub(crate) fn is_plain_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':') || c.is_control())
}

/// A manifest's ./relative/path as a path below the manifest's folder. None for an absolute path, a
/// path with .., and for the folder itself.
pub(crate) fn plain_relative(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("./").unwrap_or(raw).trim_end_matches('/');
    let mut path = PathBuf::new();
    for part in raw.split('/') {
        if !is_plain_component(part) {
            return None;
        }
        path.push(part);
    }
    path.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(path)
}

/// A folder name of a skill GOAT only reads: ^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$. GOAT's own skills
/// keep [goat2_contracts::is_valid_skill_folder_name].
pub(crate) fn is_external_skill_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_stops_at_its_limit_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "12345").unwrap();
        let read = |max| {
            let read = read_bounded_regular_file(&file, max).unwrap();
            (read.bytes.len(), read.truncated)
        };
        assert_eq!(
            [read(4), read(5), read(6)],
            [(4, true), (5, false), (5, false)]
        );
        assert!(read_bounded_regular_file(dir.path(), 5).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn links_sockets_and_devices_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (file, link) = (dir.path().join("f"), dir.path().join("l"));
        fs::write(&file, "x").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let socket = dir.path().join("s");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        for path in [link.as_path(), &socket, Path::new("/dev/zero")] {
            assert!(read_bounded_regular_file(path, 8).is_err(), "{path:?}");
        }
        // The person's own settings may be a link, a workspace's may not.
        let text = |text: &str| Some(text.to_owned());
        let inside = |path: &Path| read_confined_config(path, dir.path(), text);
        assert_eq!(read_user_config(&link, text), Ok(Some("x".to_owned())));
        assert_eq!(inside(&link), Err(Unusable));
        assert_eq!(inside(&file), Ok(Some("x".to_owned())));
        assert_eq!(inside(&dir.path().join("none")), Ok(None));
    }

    #[test]
    fn manifest_paths_stay_below_their_folder() {
        for good in ["skills", "./skills", "a/b/", "./a/b"] {
            assert!(plain_relative(good).is_some(), "{good}");
        }
        for bad in [
            "", ".", "./", "..", "../x", "a/../b", "/abs", "a//b", "a\\b", "C:/x", "a\0b", "a\nb",
        ] {
            assert_eq!(plain_relative(bad), None, "{bad:?}");
        }
    }
}
