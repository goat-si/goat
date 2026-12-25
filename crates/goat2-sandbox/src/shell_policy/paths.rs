//! Where a path in a script leads, as far as that can be known before the script runs.

use std::io::ErrorKind;
use std::path::Component;

use super::eval::plain;

/// Most links on the way to one file, as systems allow.
const MAX_LINKS: usize = 40;

/// An absolute path without empty, "." and ".." parts. Links are not followed.
pub(super) fn fold(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// A path as [plain] text, without the second name Macs give the data volume.
pub(super) fn plain_path(path: &str) -> String {
    let path = plain(path);
    match path.strip_prefix("/system/volumes/data") {
        Some(rest) if rest.starts_with('/') => rest.to_owned(),
        _ => path,
    }
}

/// Whether a place means something else in every process, or skips how paths are usually read: /proc and /dev/fd,
/// and the folders of macOS that begin with a dot, such as /.vol and /.nofollow.
fn depends_on_process(place: &str) -> bool {
    let place = plain(place);
    place.starts_with("/.")
        || ["/proc", "/dev/fd"].iter().any(|folder| {
            place
                .strip_prefix(folder)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// The same for text that may be a relative path.
pub(super) fn in_process_folder(text: &str) -> bool {
    let text = plain(text);
    depends_on_process(&text)
        || ["/proc/", "/dev/fd/"]
            .iter()
            .any(|folder| text.contains(folder))
        || text.ends_with("/proc")
        || text.ends_with("/dev/fd")
}

/// The usual streams for output, exactly by these names. What they lead to was opened by a redirection of its own.
pub(super) fn is_output_stream(target: &str) -> bool {
    matches!(
        target,
        "/dev/stdout" | "/dev/stderr" | "/dev/fd/1" | "/dev/fd/2"
    )
}

/// Where an absolute path leads as things are now, walked like the system does, one name and one link at a time.
/// Parts that do not exist yet stay as they are. None when any step on the way is not certain.
pub(super) fn follow(path: &str) -> Option<String> {
    file_names(path)?.pop()
}

/// The same with every file on the way: the path itself, then what each link in its place leads to. The last one is
/// the file itself. Links of the folders above are followed in each.
pub(super) fn file_names(path: &str) -> Option<Vec<String>> {
    let mut files = Vec::new();
    // Text and no path type, so that it reads the same on every system.
    let mut at = String::new();
    let up = |at: &mut String| at.truncate(at.rfind('/').unwrap_or(0));
    let mut links = 0;
    // The parts still to go, the next one last.
    let mut rest: Vec<String> = path.split('/').rev().map(str::to_owned).collect();
    while let Some(part) = rest.pop() {
        match part.as_str() {
            "" | "." => continue,
            ".." => {
                // Some folders of a Mac's data volume are the ones at the root, and so is the folder above them.
                if plain(&at).starts_with("/system/volumes/") {
                    return None;
                }
                up(&mut at);
                continue;
            }
            _ => {
                at.push('/');
                at.push_str(&part);
            }
        }
        if depends_on_process(&at) {
            return None;
        }
        if rest.is_empty() {
            files.push(at.clone());
        }
        match std::fs::read_link(&at) {
            Ok(target) => {
                links += 1;
                if links > MAX_LINKS {
                    return None;
                }
                if target.has_root() {
                    at.clear();
                } else {
                    up(&mut at);
                }
                for component in target.components().rev() {
                    match component {
                        Component::Normal(name) => rest.push(name.to_str()?.to_owned()),
                        Component::ParentDir => rest.push("..".to_owned()),
                        Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
                    }
                }
            }
            Err(error)
                if is_no_link(&error)
                    || matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(_) => return None,
        }
    }
    let end = if at.is_empty() { "/".to_owned() } else { at };
    if files.last() != Some(&end) {
        files.push(end);
    }
    Some(files)
}

/// Whether the system says that a file is there and is no link.
fn is_no_link(error: &std::io::Error) -> bool {
    /// ERROR_NOT_A_REPARSE_POINT, for which Rust has no kind.
    const WINDOWS_NO_LINK: i32 = 4390;
    error.kind() == ErrorKind::InvalidInput
        || (cfg!(windows) && error.raw_os_error() == Some(WINDOWS_NO_LINK))
}

/// How a path can be written: as it is and with links followed. The second value says that nothing else is possible.
pub(super) fn spellings(path: &str) -> (Vec<String>, bool) {
    let written = plain_path(&fold(path));
    match follow(path) {
        Some(real) => (vec![written, plain_path(&real)], true),
        None => (vec![written], false),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_path_is_followed_like_the_system_does_or_not_certain() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let at = |name: &str| format!("{}/{name}", root.display());
        std::fs::create_dir_all(at("guard/a/b")).unwrap();
        for (link, target) in [
            ("deep", "guard/a/b"),
            ("new", "guard/later"),
            ("top", "/"),
            ("cwd", "/proc/self/cwd"),
            ("chain", "cwd"),
            ("loop", "loop"),
            ("up", "guard/../guard"),
        ] {
            symlink(target, at(link)).unwrap();
        }
        for (path, wanted) in [
            ("x/y", Some("x/y")),
            ("deep/../../x", Some("guard/x")),
            ("deep/../../dev/stdout", Some("guard/dev/stdout")),
            ("new", Some("guard/later")),
            ("up/x", Some("guard/x")),
            ("top/proc/self/cwd/x", None),
            ("top/dev/fd/3", None),
            ("top/.nofollow/x", None),
            ("cwd/x", None),
            ("chain/x", None),
            ("loop", None),
        ] {
            assert_eq!(follow(&at(path)), wanted.map(at), "{path}");
        }
        assert_eq!(follow("/x/../proc/self/cwd"), None);
        assert_eq!(follow("/DEV/fd/3"), None);
        assert_eq!(follow("/System/Volumes/Data/private/../../x"), None);
        assert_eq!(follow("/process/x").as_deref(), Some("/process/x"));
        // The file itself agrees where it exists.
        std::fs::write(at("deep/../file"), "x").unwrap();
        let system = std::fs::canonicalize(at("deep/../file")).unwrap();
        assert_eq!(follow(&at("deep/../file")).as_deref(), system.to_str());
    }
}
