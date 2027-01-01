//! Removes an old version folder on Windows without breaking a program that still runs from it.
//!
//! Windows refuses to delete a running program but deletes the files beside it, and it lets the folder be renamed
//! meanwhile. So a folder goes in steps: nothing in it is in use, it gets a name nobody starts it by, still nothing in it
//! is in use, and only then it is deleted. A program that started in between gets its folder back.
use super::activation::versions_named_in;
use super::*;
use std::collections::BTreeSet;
use std::ops::ControlFlow::{self, Break, Continue};
use std::os::windows::fs::OpenOptionsExt;

/// Renamed, not decided yet: a program may have started from it just before.
const SET_ASIDE: &str = ".removing.";
/// Decided: files may be missing already, so it never gets its name back.
const DELETING: &str = ".deleting.";

/// The versions that the junctions in <prefix>\current and the launchers in <prefix>\bin name now.
pub(super) fn named_now(versions: &Path) -> Result<BTreeSet<String>, String> {
    let prefix = versions.parent().ok_or("no install prefix")?;
    let mut named = BTreeSet::new();
    for folder in [crate::service::windows_stable::CURRENT_DIR, "bin"] {
        let dir = prefix.join(folder);
        let unreadable = |e: io::Error| format!("cannot read {}: {e}", dir.display());
        let entries = match fs::read_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            entries => entries.map_err(unreadable)?,
        };
        for entry in entries {
            let path = entry.map_err(unreadable)?.path();
            let text = if folder == "bin" {
                if path
                    .extension()
                    .is_none_or(|e| !e.eq_ignore_ascii_case("cmd"))
                {
                    continue;
                }
                String::from_utf8_lossy(&fs::read(&path).map_err(unreadable)?).into_owned()
            } else {
                let target = crate::service::windows_stable::read(&path).map_err(unreadable)?;
                target.unwrap_or_default().to_string_lossy().into_owned()
            };
            named.extend(versions_named_in(&text, versions));
        }
    }
    Ok(named)
}

/// Fails on the first file in `dir` that a program runs or holds open, and on one this account may not write. Nobody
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

/// Answers whether it is gone. Breaks when a folder in use could not get its name back: remove nothing more then.
pub(super) fn remove_unused(path: &Path) -> ControlFlow<(), bool> {
    remove_unused_with(path, || {})
}

/// [remove_unused]; `before_rename` runs between the first check and the rename.
pub(super) fn remove_unused_with(
    path: &Path,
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
    let deleting = |name: &str| versions.join(format!("{DELETING}{name}"));
    if name.starts_with(DELETING) {
        return match check_unused(path) {
            Ok(()) => delete(path),
            Err(why) => kept(why),
        };
    }
    // One an interrupted cleanup left has lost its name already.
    let (name, aside) = match name.strip_prefix(SET_ASIDE) {
        Some(name) => (name, path.to_path_buf()),
        None => {
            if let Err(why) = check_unused(path) {
                return kept(why);
            }
            before_rename();
            // Another command may have pointed a service at it meanwhile.
            match named_now(versions) {
                Ok(named) if !named.contains(name) => {}
                Ok(_) => return kept("a service or launcher names it now".into()),
                Err(why) => return kept(why),
            }
            let aside = versions.join(format!("{SET_ASIDE}{name}"));
            if let Err(e) = fs::rename(path, &aside) {
                return kept(format!("cannot rename it: {e}"));
            }
            (name, aside)
        }
    };
    if let Err(why) = check_unused(&aside) {
        let back = crate::lock_retry::retry_io(|| fs::rename(&aside, versions.join(name)));
        return match back {
            Ok(()) => kept(why),
            Err(error) => {
                tracing::warn!(path = %aside.display(), %why, %error, "update: a folder in use could not get its name back; cleanup stopped");
                Break(())
            }
        };
    }
    let gone = deleting(name);
    match fs::rename(&aside, &gone) {
        Ok(()) => delete(&gone),
        // The next cleanup looks at it again.
        Err(e) => kept(format!("cannot rename it: {e}")),
    }
}

/// Removes links in the folder, never what they point at.
fn delete(path: &Path) -> ControlFlow<(), bool> {
    match fs::remove_dir_all(path) {
        Ok(()) => Continue(true),
        Err(error) => {
            tracing::info!(path = %path.display(), %error, "update: the next cleanup removes the rest of an old folder");
            Continue(false)
        }
    }
}

/// Whether an earlier cleanup left this folder.
pub(super) fn is_left_over(name: &str) -> bool {
    name.starts_with(SET_ASIDE) || name.starts_with(DELETING)
}

#[cfg(test)]
#[path = "old_versions_tests.rs"]
mod tests;
