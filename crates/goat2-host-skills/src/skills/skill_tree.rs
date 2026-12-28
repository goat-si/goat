//! Installs a skill folder as a whole. The new folder is built beside the old one, the old one is moved aside and
//! checked, and then the new one takes its name. A marker in [state] says what is being replaced, so whatever a crash
//! leaves is settled at the next install ([recover]): the skill is then the complete old or the complete new folder.
//!
//! Files that GOAT does not ship move along. A file that is replaced and that GOAT has no record of writing is kept as a
//! private backup first, and an edit made during the swap stops it. One lock per parent folder keeps two hosts or
//! sessions apart. No destructor here touches the disk, so a crash leaves exactly what the last step did.

mod scan;
mod state;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_host_kit::durable_fs::{
    rename_durable, sweep_stale_temps, sync_file_durable, sync_parent_dir,
};
use goat2_host_store::safe_files::{
    EditError, create_backup, create_private, file_sha256, lock_within, open_lock_file,
    open_regular, prune_backups,
};

use self::scan::{Entry, Tree, below, scan};
use self::state::{Files, Replacing, STATE_FILE, State, edit_state, read_state, set_state_aside};
use super::skill_approval::{random_hex, sha256_hex};

const GUIDE: &str = "SKILL.md";
const LOCK_FILE: &str = ".goat-skills.lock";
/// The longest that all installs of one [Installer] wait for the lock together.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The files of a skill by their `/` separated path.
pub(super) type SkillFiles = BTreeMap<&'static str, Cow<'static, str>>;

#[derive(Debug, thiserror::Error)]
pub(super) enum SkillTreeError {
    #[error("another process is installing skills")]
    Locked,
    #[error("the skill was changed while it was being replaced")]
    Changed,
    #[error("an earlier replacement of the skill is not cleaned up yet")]
    Unsettled,
    #[error("{0} is in the way")]
    InTheWay(String),
    #[error("the state of the installed skills is unreadable: {0}")]
    State(#[from] serde_json::Error),
    #[error(transparent)]
    Edit(#[from] EditError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What was just done. Tests stop an install after each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Marked,
    Staged,
    MovedAside,
    Published,
    Committed,
    Restored,
    Kept,
    OldRemoved,
    StagedRemoved,
}

type Observer<'a> = &'a mut dyn FnMut(Step) -> io::Result<()>;

/// Installs the skills of one session start.
pub(super) struct Installer {
    deadline: Instant,
}

impl Installer {
    pub(super) fn new() -> Self {
        Self {
            deadline: Instant::now() + LOCK_WAIT,
        }
    }

    /// Makes `dir` hold `files` and returns the path of its guide. When that fails, a guide that is already there is
    /// still good to read: it is an older one or a person's own. None when there is none.
    pub(super) fn install(&self, dir: &Path, files: &SkillFiles) -> Option<PathBuf> {
        if let Err(error) = install(dir, files, self.deadline, &mut |_| Ok(())) {
            let skill = dir.file_name().unwrap_or_default().to_string_lossy();
            tracing::warn!(%skill, %error, "a built-in skill could not be updated");
        }
        let guide = dir.join(GUIDE);
        guide.is_file().then_some(guide)
    }
}

fn install(
    dir: &Path,
    files: &SkillFiles,
    deadline: Instant,
    observe: Observer<'_>,
) -> Result<(), SkillTreeError> {
    let (Some(folder), Some(skill)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str()))
    else {
        return Err(SkillTreeError::InTheWay(dir.display().to_string()));
    };
    let wanted: Files = files
        .iter()
        .map(|(rel, text)| ((*rel).to_owned(), sha256_hex(text.as_bytes())))
        .collect();
    if is_current(folder, skill, &wanted) {
        return Ok(());
    }
    fs::create_dir_all(folder)?;
    let _lock = lock(folder, deadline)?;
    recover(folder, observe)?;
    let mut backups = Vec::new();
    edit_state(folder, |state| {
        prune_backups(folder, &mut state.backups);
        backups.clone_from(&state.backups);
    })?;
    let state = read_state(folder)?;
    if state.replacing.contains_key(skill) {
        return Err(SkillTreeError::Unsettled);
    }
    let live = scan(dir)?;
    let installed = state.installed.get(skill).cloned().unwrap_or_default();
    // Files of an older version that nobody changed. Changed ones are the person's now.
    let obsolete: BTreeSet<&str> = installed
        .iter()
        .filter(|(rel, sha)| {
            !wanted.contains_key(*rel) && live.as_ref().and_then(|t| t.sha_of(rel)) == Some(*sha)
        })
        .map(|(rel, _)| rel.as_str())
        .collect();
    if live.as_ref().is_some_and(|tree| tree.holds(&wanted)) && obsolete.is_empty() {
        return edit_state(folder, |state| {
            state.installed.insert(skill.to_owned(), wanted.clone());
        });
    }
    for (rel, sha) in &wanted {
        let there = live.as_ref().and_then(|tree| tree.sha_of(rel));
        // Not the new text and not known to be GOAT's older one, so somebody may have written it.
        if there.is_some() && there != Some(sha) && there != installed.get(rel) {
            let mut bytes = Vec::new();
            open_regular(&below(dir, rel))?.read_to_end(&mut bytes)?;
            let stem = format!(".{skill}.{}.goat-backup-", rel.replace('/', "--"));
            let record = create_backup(folder, &stem, &bytes)?;
            tracing::info!(%skill, file = %rel, backup = %record.file, "kept a replaced guide");
            if !backups.contains(&record) {
                backups.push(record);
            }
        }
    }
    let id = random_hex::<8>();
    let marker = Replacing {
        previous_hash: live.as_ref().map(Tree::hash),
        staged: format!(".{skill}.goat-staged-{id}"),
        previous: format!(".{skill}.goat-previous-{id}"),
        committed: false,
        files: wanted,
    };
    edit_state(folder, |state| {
        state.backups.clone_from(&backups);
        state.replacing.insert(skill.to_owned(), marker.clone());
    })?;
    let swapped = swap(dir, &marker, live.as_ref(), files, &obsolete, observe);
    let settled = settle(folder, skill, &marker, observe);
    if let Err(error) = settled {
        tracing::warn!(%skill, %error, "a replaced skill is cleaned up at the next install");
    }
    swapped
}

/// Whether nothing is to do, found out without the lock.
fn is_current(folder: &Path, skill: &str, wanted: &Files) -> bool {
    let dir = folder.join(skill);
    read_state(folder).is_ok_and(|state| {
        !state.replacing.contains_key(skill) && state.installed.get(skill) == Some(wanted)
    }) && wanted
        .iter()
        .all(|(rel, sha)| file_sha256(&below(&dir, rel)).is_ok_and(|there| there == *sha))
}

fn lock(folder: &Path, deadline: Instant) -> Result<File, SkillTreeError> {
    let file = open_lock_file(&folder.join(LOCK_FILE))?;
    if lock_within(&file, deadline.saturating_duration_since(Instant::now()))? {
        Ok(file)
    } else {
        Err(SkillTreeError::Locked)
    }
}

/// Puts the new folder in the place of the old one. An error leaves the rest to [settle].
fn swap(
    dir: &Path,
    marker: &Replacing,
    live: Option<&Tree>,
    files: &SkillFiles,
    obsolete: &BTreeSet<&str>,
    observe: Observer<'_>,
) -> Result<(), SkillTreeError> {
    let (staged, previous) = (
        dir.with_file_name(&marker.staged),
        dir.with_file_name(&marker.previous),
    );
    observe(Step::Marked)?;
    stage(&staged, dir, live, files, obsolete)?;
    sync_folder_of(dir)?;
    observe(Step::Staged)?;
    if marker.previous_hash.is_some() {
        rename_durable(dir, &previous)?;
        sync_folder_of(dir)?;
        observe(Step::MovedAside)?;
        // Nobody finds the old folder under its name any more, so this is the last word on what is in it.
        if scan(&previous)?.map(|tree| tree.hash()) != marker.previous_hash {
            return Err(SkillTreeError::Changed);
        }
    }
    rename_durable(&staged, dir)?;
    if let Err(error) = sync_folder_of(dir).and_then(|()| observe(Step::Published)) {
        tracing::warn!(%error, "could not sync the folder of a replaced skill");
    }
    Ok(())
}

fn sync_folder_of(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), sync_parent_dir)
}

/// Builds the new folder: `files`, and everything in the old one that GOAT does not own.
fn stage(
    staged: &Path,
    dir: &Path,
    live: Option<&Tree>,
    files: &SkillFiles,
    obsolete: &BTreeSet<&str>,
) -> Result<(), SkillTreeError> {
    create_private_dir(staged)?;
    let mut folders = BTreeSet::from([PathBuf::new()]);
    for (rel, text) in files {
        let path = Path::new(rel);
        let parent = path.parent().unwrap_or(Path::new(""));
        for folder in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if live
                .and_then(|tree| tree.entries.get(folder))
                .is_some_and(|entry| !matches!(entry, Entry::Folder { .. }))
            {
                return Err(SkillTreeError::InTheWay(folder.display().to_string()));
            }
            if folders.insert(folder.to_owned()) {
                create_private_dir(&staged.join(folder))?;
            }
        }
        let mode = match live.and_then(|tree| tree.entries.get(path)) {
            Some(Entry::Folder { .. }) => return Err(SkillTreeError::InTheWay((*rel).to_owned())),
            Some(Entry::File { mode, .. }) => Some(*mode),
            Some(Entry::Link(_)) | None => None,
        };
        write_file(&below(staged, rel), &mut text.as_bytes(), mode)?;
    }
    let owned: BTreeSet<&Path> = files.keys().chain(obsolete).map(Path::new).collect();
    let kept = live.into_iter().flat_map(|tree| &tree.entries);
    for (rel, entry) in kept.filter(|(rel, _)| !owned.contains(rel.as_path())) {
        match entry {
            Entry::Folder { .. } => {
                if folders.insert(rel.clone()) {
                    create_private_dir(&staged.join(rel))?;
                }
            }
            Entry::File { mode, .. } => {
                write_file(
                    &staged.join(rel),
                    &mut open_regular(&dir.join(rel))?,
                    Some(*mode),
                )?;
            }
            Entry::Link(to) => link(to, &dir.join(rel), &staged.join(rel))?,
        }
    }
    // From the inside out, since a folder may lose the right to be written to.
    for rel in folders.iter().rev() {
        let path = staged.join(rel);
        if let Some(Entry::Folder { mode }) = live.and_then(|tree| tree.entries.get(rel)) {
            set_mode(&path, *mode)?;
        }
        sync_parent_dir(&path)?;
    }
    Ok(())
}

/// Settles every replacement that a crash or a failed cleanup left, in a fixed way that depends only on what is on disk.
fn recover(folder: &Path, observe: Observer<'_>) -> Result<(), SkillTreeError> {
    // No one else writes the state while the lock is held, so these are leftovers of a crash.
    sweep_stale_temps(folder, &format!(".{STATE_FILE}."), ".tmp")?;
    let state = match read_state(folder) {
        Err(SkillTreeError::State(error)) => {
            tracing::warn!(%error, "the state of the installed skills is unreadable; moved aside");
            // In this order it is done again when the host dies in between.
            restore_unnamed(folder)?;
            set_state_aside(folder)?;
            State::default()
        }
        state => state?,
    };
    for (skill, marker) in &state.replacing {
        if let Err(error) = settle(folder, skill, marker, observe) {
            tracing::warn!(%skill, %error, "a replaced skill could not be cleaned up");
        }
    }
    Ok(())
}

/// Ends the replacement that `marker` describes, whichever step it got to. The marker goes last, so that this can stop
/// anywhere and start again.
fn settle(
    folder: &Path,
    skill: &str,
    marker: &Replacing,
    observe: Observer<'_>,
) -> Result<(), SkillTreeError> {
    let trusted = super::safe_fs::is_plain_component(skill)
        && is_ours(skill, "staged", &marker.staged)
        && is_ours(skill, "previous", &marker.previous);
    if !trusted {
        tracing::warn!("a replacement with foreign paths is forgotten; its files stay");
        return edit_state(folder, |state| {
            state.replacing.remove(skill);
        });
    }
    let live = folder.join(skill);
    let staged = folder.join(&marker.staged);
    let previous = folder.join(&marker.previous);
    let holds_new = || matches!(scan(&live), Ok(Some(tree)) if tree.holds(&marker.files));
    let mut landed = false;
    match (exists(&live)?, is_folder(&previous)?) {
        // Part of the old folder may be gone already, so it is no longer good for anything.
        (_, true) if marker.committed => {
            remove_folder(&previous)?;
            observe(Step::OldRemoved)?;
        }
        // The new one never took the name: the old one gets it back, with any edit made to it.
        (false, true) => {
            rename_durable(&previous, &live)?;
            sync_parent_dir(folder)?;
            observe(Step::Restored)?;
        }
        (true, true) => {
            // The staged folder is gone only when it became the live one.
            let replaced = !is_folder(&staged)?
                && holds_new()
                && scan(&previous)?.map(|tree| tree.hash()) == marker.previous_hash;
            if replaced {
                // Said first: once files are gone the old folder does not have its hash any more.
                edit_state(folder, |state| {
                    if let Some(marker) = state.replacing.get_mut(skill) {
                        marker.committed = true;
                    }
                    let files = marker.files.clone();
                    state.installed.insert(skill.to_owned(), files);
                })?;
                observe(Step::Committed)?;
                remove_folder(&previous)?;
                observe(Step::OldRemoved)?;
            } else {
                // Somebody else's folder has the name, or one of the two was edited. Neither may go.
                let kept = format!(".{skill}.goat-kept-{}", random_hex::<8>());
                rename_durable(&previous, &folder.join(&kept))?;
                sync_parent_dir(folder)?;
                tracing::warn!(%skill, %kept, "kept the old folder of a skill that was changed");
                observe(Step::Kept)?;
            }
        }
        (true, false) => landed = marker.previous_hash.is_none() && holds_new(),
        (false, false) => {}
    }
    if is_folder(&staged)? {
        remove_folder(&staged)?;
        observe(Step::StagedRemoved)?;
    }
    sync_parent_dir(folder)?;
    edit_state(folder, |state| {
        state.replacing.remove(skill);
        if landed {
            let files = marker.files.clone();
            state.installed.insert(skill.to_owned(), files);
        }
    })
}

/// Without a readable state: gives each skill that is missing its old folder back, when there is just one.
fn restore_unnamed(folder: &Path) -> Result<(), SkillTreeError> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in fs::read_dir(folder)? {
        let Ok(name) = entry?.file_name().into_string() else {
            continue;
        };
        let skill = name
            .strip_prefix('.')
            .and_then(|rest| rest.split_once(".goat-previous-"))
            .map(|(skill, _)| skill.to_owned());
        if let Some(skill) = skill
            && is_ours(&skill, "previous", &name)
            && is_folder(&folder.join(&name))?
        {
            found.entry(skill).or_default().push(name);
        }
    }
    for (skill, names) in found {
        let live = folder.join(&skill);
        if let [name] = names.as_slice()
            && super::safe_fs::is_plain_component(&skill)
            && !exists(&live)?
        {
            rename_durable(&folder.join(name), &live)?;
        }
    }
    Ok(sync_parent_dir(folder)?)
}

/// Whether `name` is one that [install] gives to a folder of `skill`. The state is a file, so it may say anything.
fn is_ours(skill: &str, kind: &str, name: &str) -> bool {
    name.strip_prefix(&format!(".{skill}.goat-{kind}-"))
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// A real folder, not a link to one.
fn is_folder(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir() && !goat2_host_store::safe_files::is_link_like(&meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn remove_folder(path: &Path) -> io::Result<()> {
    // A folder that may not be written to does not let its files go.
    #[cfg(unix)]
    if let Ok(Some(tree)) = scan(path) {
        for (rel, entry) in &tree.entries {
            if matches!(entry, Entry::Folder { mode } if mode & 0o700 != 0o700) {
                set_mode(&path.join(rel), 0o700)?;
            }
        }
    }
    fs::remove_dir_all(path)
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}

fn write_file(path: &Path, from: &mut dyn Read, mode: Option<u32>) -> io::Result<()> {
    let mut file = create_private(path)?;
    io::copy(from, &mut file)?;
    if let Some(mode) = mode {
        set_mode(path, mode)?;
    }
    sync_file_durable(&file)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn link(to: &Path, _old: &Path, new: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(to, new)
}

#[cfg(windows)]
fn link(to: &Path, old: &Path, new: &Path) -> io::Result<()> {
    if fs::metadata(old).is_ok_and(|meta| meta.is_dir()) {
        std::os::windows::fs::symlink_dir(to, new)
    } else {
        std::os::windows::fs::symlink_file(to, new)
    }
}
