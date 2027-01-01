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

/// A larger file in bin is a program and not read.
const MAX_TEXT: u64 = 1024 * 1024;

/// The GOAT tasks of this account, each with its path.
pub(super) fn tasks() -> Result<Vec<(String, String)>, String> {
    let all = crate::uninstall::tasks::all();
    let all = all.map_err(|e| format!("cannot read the scheduled tasks: {e}"))?;
    Ok(all.into_iter().map(|task| (task.path, task.xml)).collect())
}

/// Every text that can name a version: the tasks, and what [texts_now] reads. An error says which one cannot be read or does
/// not say plainly what it names.
pub(super) fn texts(
    versions: &Path,
    tasks: Result<Vec<(String, String)>, String>,
) -> Result<Vec<String>, String> {
    // A link to a folder that an interrupted cleanup left without its name would lead nowhere.
    for entry in fs::read_dir(versions).into_iter().flatten().flatten() {
        if let Some(name) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.strip_prefix(SET_ASIDE))
        {
            // Fails when that version was installed again.
            let _ = fs::rename(entry.path(), versions.join(name));
        }
    }
    let mut texts = Vec::new();
    for (path, xml) in tasks? {
        check_plain(&xml).map_err(|why| format!("the scheduled task {path} {why}"))?;
        texts.push(xml);
    }
    texts.extend(texts_now(versions)?);
    Ok(texts)
}

/// The files in <prefix>\bin and where the links in <prefix>\current lead in the end.
fn texts_now(versions: &Path) -> Result<Vec<String>, String> {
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
            if folder != "bin" {
                let end = fs::canonicalize(&path).map_err(|e| unreadable(&path, e))?;
                texts.push(end.to_string_lossy().into_owned());
                continue;
            }
            let meta = fs::metadata(&path).map_err(|e| unreadable(&path, e))?;
            if !meta.is_file() || meta.len() > MAX_TEXT {
                continue;
            }
            let bytes = fs::read(&path).map_err(|e| unreadable(&path, e))?;
            // Without its zero bytes UTF-16 text reads like any other.
            let text = String::from_utf8_lossy(&bytes).replace('\0', "");
            let is_launcher = (path.extension().and_then(|e| e.to_str()))
                .is_some_and(|e| ["cmd", "bat", "ps1"].contains(&&*e.to_ascii_lowercase()));
            if is_launcher {
                check_plain(&text).map_err(|why| format!("{} {why}", path.display()))?;
            }
            texts.push(text);
        }
    }
    Ok(texts)
}

/// Fails on a text that names a version folder by a short name, such as GOAT2-~1, or through a variable.
fn check_plain(text: &str) -> Result<(), String> {
    let text = text.to_ascii_lowercase().replace('/', "\\");
    for rest in text.split("versions\\").skip(1) {
        let name = rest.trim_start_matches('\\').split(['\\', '"', '\r', '\n']);
        let name = name.into_iter().next().unwrap_or_default();
        let short =
            |(at, _): (usize, &str)| name[at + 1..].starts_with(|c: char| c.is_ascii_digit());
        if name.contains('%') || name.contains('$') || name.match_indices('~').any(short) {
            return Err(format!("does not say plainly which version {name} is"));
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

/// Removes the folder or says why it stays. Breaks when it could not get its name back: remove nothing more then. "tasks" are
/// the texts that are read only once for an update.
pub(super) fn remove_unused(path: &Path, tasks: &[String]) -> Removal {
    remove_unused_with(path, tasks, || {})
}

type Removal = ControlFlow<String, Result<(), String>>;

/// [remove_unused]; "before_rename" runs between the first look and the rename.
fn remove_unused_with(path: &Path, tasks: &[String], before_rename: impl FnOnce()) -> Removal {
    let kept = |why: String| Continue(Err(why));
    let cannot_rename = |e: io::Error| kept(format!("cannot rename {}: {e}", path.display()));
    let (Some(versions), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return kept(format!("{} has no usable name", path.display()));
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
                return cannot_rename(e);
            }
            (name, aside)
        }
    };
    let home = versions.join(name);
    // Installed again meanwhile, so the names mean that one.
    let is_back = home.exists();
    let named = || match texts_now(versions)? {
        now if names(&now, name) || names(tasks, name) => {
            Err(format!("something names {} now", home.display()))
        }
        _ => Ok(()),
    };
    let free = if is_back { Ok(()) } else { named() };
    if let Err(why) = free.and_then(|()| check_unused(&aside)) {
        if is_back {
            return kept(why);
        }
        return match crate::lock_retry::retry_io(|| fs::rename(&aside, &home)) {
            Ok(()) => kept(why),
            Err(e) => Break(format!(
                "{} could not get its name back ({e}) after {why}",
                aside.display()
            )),
        };
    }
    let gone = versions.join(format!("{DELETING}{name}"));
    match fs::rename(&aside, &gone) {
        Ok(()) => delete(&gone),
        // The next cleanup looks at it again.
        Err(e) => cannot_rename(e),
    }
}

/// Removes links in the folder, never what they point at. The next cleanup goes on with what is left.
fn delete(path: &Path) -> Removal {
    let gone = fs::remove_dir_all(path);
    Continue(gone.map_err(|e| format!("cannot delete all of {}: {e}", path.display())))
}

/// Whether an earlier cleanup left this folder.
pub(super) fn is_left_over(name: &str) -> bool {
    name.starts_with(SET_ASIDE) || name.starts_with(DELETING)
}

#[cfg(test)]
#[path = "old_versions_tests.rs"]
mod tests;
