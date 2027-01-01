//! Removes an old version folder on Windows without breaking a program that still runs from it.
//!
//! Windows refuses to delete a running program but deletes the files beside it, and it lets the folder be renamed
//! meanwhile. So a folder goes in steps: nothing in it is in use, it gets a name nobody starts it by, nothing names it and
//! still nothing in it is in use, and only then it is deleted. Otherwise it gets its name back.
//!
//! The caller holds the prefix lock. So does everything of GOAT that points a launcher or a service at a version.
use super::*;
use std::ops::ControlFlow::{self, Break, Continue};
use std::os::windows::fs::OpenOptionsExt;

/// Renamed, not decided yet: a program may have started from it just before.
const SET_ASIDE: &str = ".removing.";
/// Decided: files may be missing already, so it never gets its name back.
const DELETING: &str = ".deleting.";

/// Everything that can name a version now: the files in <prefix>\bin and where the links in <prefix>\current lead in the
/// end. An error when one cannot be read.
pub(super) fn texts_now(versions: &Path) -> Result<Vec<String>, String> {
    let prefix = versions.parent().ok_or("no install prefix")?;
    let unreadable = |path: &Path, e: io::Error| format!("cannot read {}: {e}", path.display());
    fs::read_dir(versions).map_err(|e| unreadable(versions, e))?;
    let mut texts = Vec::new();
    for folder in ["bin", crate::service::windows_stable::CURRENT_DIR] {
        let dir = prefix.join(folder);
        let entries = match fs::read_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            entries => entries.map_err(|e| unreadable(&dir, e))?,
        };
        for entry in entries {
            let path = entry.map_err(|e| unreadable(&dir, e))?.path();
            texts.push(if folder != "bin" {
                let end = fs::canonicalize(&path).map_err(|e| unreadable(&path, e))?;
                end.to_string_lossy().into_owned()
            } else if path.is_dir() {
                continue;
            } else {
                let bytes = fs::read(&path).map_err(|e| unreadable(&path, e))?;
                // Without its zero bytes UTF-16 text reads like any other.
                String::from_utf8_lossy(&bytes).replace('\0', "")
            });
        }
    }
    check_plain(&texts)?;
    Ok(texts)
}

/// Fails on a text that names a version folder by a short name, such as GOAT2-~1, or through a variable.
pub(super) fn check_plain(texts: &[String]) -> Result<(), String> {
    for text in texts {
        let text = text.to_ascii_lowercase().replace('/', "\\");
        for rest in text.split("versions\\").skip(1) {
            let name = rest.trim_start_matches('\\').split(['\\', '"', '\r', '\n']);
            let name = name.into_iter().next().unwrap_or_default();
            let short =
                |(at, _): (usize, &str)| name[at + 1..].starts_with(|c: char| c.is_ascii_digit());
            if name.contains('%') || name.contains('$') || name.match_indices('~').any(short) {
                return Err(format!("cannot tell which version {name} is"));
            }
        }
    }
    Ok(())
}

/// Whether a text holds the name anywhere. That keeps one too many rather than one too few.
pub(super) fn names(texts: &[String], version: &str) -> bool {
    let version = version.to_ascii_lowercase();
    (texts.iter()).any(|text| text.to_ascii_lowercase().contains(&version))
}

/// Fails on the first file in the folder that a program runs or holds open, and on one this account may not write. Nobody
/// else can open a file while it is looked at, so this is only for a folder that nothing names. Follows no link.
fn check_unused(dir: &Path) -> Result<(), String> {
    let failed = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
    for entry in fs::read_dir(dir).map_err(|e| failed(dir, e))? {
        let entry = entry.map_err(|e| failed(dir, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| failed(&path, e))?;
        if kind.is_dir() {
            check_unused(&path)?;
        } else if kind.is_file() {
            let alone = fs::OpenOptions::new().write(true).share_mode(0).open(&path);
            drop(alone.map_err(|e| failed(&path, e))?);
        }
    }
    Ok(())
}

/// Answers whether the folder is gone. Breaks when it could not get its name back: remove nothing more then. "tasks" are the
/// texts that are read only once for an update.
pub(super) fn remove_unused(path: &Path, tasks: &[String]) -> ControlFlow<(), bool> {
    remove_unused_with(path, tasks, || {})
}

/// [remove_unused]; "before_rename" runs between the first look and the rename.
fn remove_unused_with(
    path: &Path,
    tasks: &[String],
    before_rename: impl FnOnce(),
) -> ControlFlow<(), bool> {
    let kept = |why: String| {
        tracing::info!(path = %path.display(), %why, "update: kept an old folder");
        Continue(false)
    };
    let (Some(versions), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return kept("it has no usable name".into());
    };
    if let Err(why) = check_unused(path)
        && !name.starts_with(SET_ASIDE)
    {
        return kept(why);
    }
    if name.starts_with(DELETING) {
        return delete(path);
    }
    // One an interrupted cleanup left has lost its name already.
    let (name, aside) = match name.strip_prefix(SET_ASIDE) {
        Some(name) => (name, path.to_path_buf()),
        None => {
            before_rename();
            let aside = versions.join(format!("{SET_ASIDE}{name}"));
            if let Err(e) = fs::rename(path, &aside) {
                return kept(format!("cannot rename it: {e}"));
            }
            (name, aside)
        }
    };
    let home = versions.join(name);
    // Installed again meanwhile, so the names mean that one.
    let is_back = home.exists();
    let named = || match texts_now(versions)? {
        now if names(&now, name) || names(tasks, name) => Err("something names it".to_owned()),
        _ => Ok(()),
    };
    let free = if is_back { Ok(()) } else { named() };
    if let Err(why) = free.and_then(|()| check_unused(&aside)) {
        if is_back {
            return kept(why);
        }
        return match crate::lock_retry::retry_io(|| fs::rename(&aside, &home)) {
            Ok(()) => kept(why),
            Err(error) => {
                tracing::warn!(path = %aside.display(), %why, %error, "update: a folder could not get its name back; cleanup stopped");
                Break(())
            }
        };
    }
    let gone = versions.join(format!("{DELETING}{name}"));
    match fs::rename(&aside, &gone) {
        Ok(()) => delete(&gone),
        // The next cleanup looks at it again.
        Err(e) => kept(format!("cannot rename it: {e}")),
    }
}

/// Removes links in the folder, never what they point at.
fn delete(path: &Path) -> ControlFlow<(), bool> {
    let done = fs::remove_dir_all(path);
    if let Err(error) = &done {
        tracing::info!(path = %path.display(), %error, "update: the next cleanup removes the rest of an old folder");
    }
    Continue(done.is_ok())
}

/// Whether an earlier cleanup left this folder.
pub(super) fn is_left_over(name: &str) -> bool {
    name.starts_with(SET_ASIDE) || name.starts_with(DELETING)
}

#[cfg(test)]
#[path = "old_versions_tests.rs"]
mod tests;
