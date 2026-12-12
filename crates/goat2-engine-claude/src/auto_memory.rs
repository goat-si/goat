//! Claude auto-memory turn rollback (Part 15 P15-3).
//!
//! Claude Code keeps its own "auto memory" as markdown files in
//! `<config>/projects/<project>/memory/`, a folder it names in every `system/init` frame
//! (`memory_paths.auto`). Those files live outside the workspace, so rewinding a turn's files
//! (`rewind_files`) leaves a memory the undone turn wrote in place, and the next turn reads it as if
//! the undone turn had happened.
//!
//! [Journal] traces every successful `Write` and `Edit` whose `tool_use_result` names a markdown
//! file in that folder, keyed by the turn's prompt uuid (the `user_message_id` `rewind_files`
//! takes): the content before (Claude's own `originalFile`; none when the write created the file)
//! and the content the write left (`content` for `Write`, `originalFile` with the edit applied for
//! `Edit`). A write to that folder it cannot trace (another tool, an unknown result shape, a frame
//! with several results, too large a file) is remembered as untraceable.
//!
//! A rollback from a prompt undoes the writes of that turn and of every later one, file by file
//! ([decide]), comparing texts without the frontmatter `modified:` stamp ([without_modified_stamp]):
//! - the file already holds the content from before the first undone write: nothing to do;
//! - it still holds what the last undone write left: the content from before is put back, or the
//!   file is deleted when the first undone write created it;
//! - anything else (another thread in the same project, the person, Claude's own consolidation
//!   changed it since, or a write was untraceable): the file is kept and counted as kept.
//!
//! Fail closed: only a folder shaped `.../projects/<project>/memory` counts, only plain names below it
//! ending in `.md` are touched, a link or anything but a regular file is never read, written or
//! deleted, and a restore writes a sibling temporary file and renames it over the target.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// Turns remembered; the oldest go first (a rollback from a forgotten prompt does nothing).
pub(crate) const MAX_TURNS: usize = 128;
/// Largest text remembered per image; a larger write is untraceable.
pub(crate) const MAX_IMAGE_BYTES: usize = 1 << 20;
/// Text kept across the whole journal before the oldest turns go.
pub(crate) const MAX_JOURNAL_BYTES: usize = 16 << 20;
/// Subagent memory writes announced and not yet answered, kept at most.
const MAX_PENDING: usize = 256;

/// What one turn did to one memory file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FileTrace {
    /// Content before the turn's first write (None: the write created the file) and after its last.
    Traced {
        before: Option<String>,
        after: String,
    },
    /// The turn wrote the file in a way the journal could not follow.
    Untraceable,
}

impl FileTrace {
    fn bytes(&self) -> usize {
        match self {
            Self::Traced { before, after } => before.as_ref().map_or(0, String::len) + after.len(),
            Self::Untraceable => 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct TurnTrace {
    /// The prompt uuid GOAT wrote for the turn; None for writes before any GOAT turn.
    prompt_uuid: Option<String>,
    files: BTreeMap<PathBuf, FileTrace>,
}

/// One file a rollback considers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileUndo {
    /// Path below the memory folder (plain names only).
    pub relative: PathBuf,
    /// Content before the first undone write, when every undone write was traced.
    pub before: Option<String>,
    /// Content after the last undone write; None when a write was untraceable.
    pub after: Option<String>,
}

/// What a rollback does to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// The file already holds the content from before.
    Unchanged,
    /// Put the content from before back.
    Restore(String),
    /// Delete the file the undone writes created.
    Delete,
    /// Changed since (or not traceable): left as it is.
    Keep,
}

/// Counts a rollback reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RollbackSummary {
    pub restored: usize,
    pub deleted: usize,
    pub kept: usize,
    pub unchanged: usize,
}

impl RollbackSummary {
    pub(crate) fn to_json(self, dry_run: bool) -> Value {
        serde_json::json!({
            "dryRun": dry_run,
            "restored": self.restored,
            "deleted": self.deleted,
            "kept": self.kept,
            "unchanged": self.unchanged,
        })
    }
}

/// The per-session journal of auto-memory writes (see the module docs).
#[derive(Debug, Default)]
pub(crate) struct Journal {
    dir: Option<PathBuf>,
    turns: VecDeque<TurnTrace>,
    bytes: usize,
    /// Subagent `Write` / `Edit` calls to a memory file Claude announced and has not answered:
    /// tool use id -> file as the input names it.
    pending: HashMap<String, String>,
}

/// `text` without the `modified:` lines of a leading `---` frontmatter block (an unchanged
/// memory Claude stamps again still compares equal). Text without frontmatter is returned whole.
pub(crate) fn without_modified_stamp(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return String::new();
    };
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(first);
    let mut closed = false;
    for line in lines.by_ref() {
        let bare = line.trim_end_matches(['\r', '\n']);
        if bare == "---" {
            out.push_str(line);
            closed = true;
            break;
        }
        if bare.starts_with("modified:") {
            continue;
        }
        out.push_str(line);
    }
    if !closed {
        return text.to_owned();
    }
    for line in lines {
        out.push_str(line);
    }
    out
}

fn same(left: &str, right: &str) -> bool {
    without_modified_stamp(left) == without_modified_stamp(right)
}

/// What to do with one file given what it holds now (None: missing).
pub(crate) fn decide(undo: &FileUndo, current: Option<&str>) -> Decision {
    let Some(after) = undo.after.as_deref() else {
        return Decision::Keep;
    };
    match (current, undo.before.as_deref()) {
        (None, None) => Decision::Unchanged,
        (None, Some(_)) => Decision::Keep,
        (Some(now), Some(before)) if same(now, before) => Decision::Unchanged,
        (Some(now), before) if same(now, after) => match before {
            Some(before) => Decision::Restore(before.to_owned()),
            None => Decision::Delete,
        },
        (Some(_), _) => Decision::Keep,
    }
}

/// The memory folder named by a `system/init` frame, when it is shaped
/// `<absolute>/projects/<project>/memory` with plain names only.
pub(crate) fn memory_dir_from_init(init: &Value) -> Option<PathBuf> {
    let raw = init
        .get("memory_paths")
        .and_then(|paths| paths.get("auto"))
        .and_then(Value::as_str)?;
    if raw.trim().is_empty() || raw.chars().any(char::is_control) {
        return None;
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return None;
    }
    let mut normal = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {}
            Component::Normal(name) => normal.push(name.to_str()?),
            Component::CurDir | Component::ParentDir => return None,
        }
    }
    match normal.as_slice() {
        [.., projects, project, memory]
            if *projects == "projects" && !project.is_empty() && *memory == "memory" =>
        {
            Some(path.components().collect())
        }
        _ => None,
    }
}

/// `file` below `dir` as plain names ending in `.md` (case-insensitive), or None.
fn relative_markdown(dir: &Path, file: &str) -> Option<PathBuf> {
    if file.chars().any(char::is_control) {
        return None;
    }
    let rest = Path::new(file).strip_prefix(dir).ok()?;
    let mut out = PathBuf::new();
    for component in rest.components() {
        match component {
            Component::Normal(name) => out.push(name),
            _ => return None,
        }
    }
    let is_markdown = out
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
    (is_markdown && out.components().count() > 0).then_some(out)
}

/// `original` with `old` replaced by `new` the way Claude's `Edit` does it (the first match, or
/// every match with `replace_all`); None when `old` is empty or missing.
fn apply_edit(original: &str, old: &str, new: &str, replace_all: bool) -> Option<String> {
    if old.is_empty() || !original.contains(old) {
        return None;
    }
    Some(if replace_all {
        original.replace(old, new)
    } else {
        original.replacen(old, new, 1)
    })
}

/// What one traced write did to a file.
struct TracedWrite {
    /// The path as Claude wrote it.
    file: String,
    before: Option<String>,
    after: String,
}

/// What one `tool_use_result` did to a file; `Err` with the path when it names a file but its shape
/// cannot be followed.
fn trace_result(result: &Value) -> Option<Result<TracedWrite, String>> {
    let file = result.get("filePath").and_then(Value::as_str)?.to_owned();
    let original = match result.get("originalFile") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Null) | None => None,
        Some(_) => return Some(Err(file)),
    };
    let traced = match result.get("type").and_then(Value::as_str) {
        // Write: `create` (no file before) or `update` (Claude read it first).
        Some(kind @ ("create" | "update")) => {
            let Some(content) = result.get("content").and_then(Value::as_str) else {
                return Some(Err(file));
            };
            if kind == "update" && original.is_none() {
                return Some(Err(file));
            }
            let before = if kind == "create" { None } else { original };
            Some((before, content.to_owned()))
        }
        _ => match (
            original,
            result.get("oldString").and_then(Value::as_str),
            result.get("newString").and_then(Value::as_str),
        ) {
            // Edit, unless the person changed the proposed edit before it was applied.
            (Some(original), Some(old), Some(new))
                if result.get("userModified").and_then(Value::as_bool) != Some(true) =>
            {
                let replace_all = result.get("replaceAll").and_then(Value::as_bool) == Some(true);
                apply_edit(&original, old, new, replace_all).map(|after| (Some(original), after))
            }
            _ => None,
        },
    };
    Some(match traced {
        Some((before, after))
            if after.len() <= MAX_IMAGE_BYTES
                && before.as_ref().is_none_or(|b| b.len() <= MAX_IMAGE_BYTES) =>
        {
            Ok(TracedWrite {
                file,
                before,
                after,
            })
        }
        _ => Err(file),
    })
}

impl Journal {
    /// The memory folder, once a `system/init` frame named one.
    pub(crate) fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Learns the memory folder from a `system/init` frame. The first turn starts before Claude's
    /// first init, so learning the folder keeps the turns begun so far; a later init naming another
    /// folder (the workspace changed) forgets the turns traced against the old one.
    pub(crate) fn on_init(&mut self, init: &Value) {
        if let Some(dir) = memory_dir_from_init(init) {
            if self.dir.as_ref().is_some_and(|known| *known != dir) {
                self.turns.clear();
                self.bytes = 0;
            }
            self.dir = Some(dir);
        }
    }

    /// A GOAT turn with prompt `prompt_uuid` starts: later writes belong to it.
    pub(crate) fn begin_turn(&mut self, prompt_uuid: &str) {
        self.turns.push_back(TurnTrace {
            prompt_uuid: Some(prompt_uuid.to_owned()),
            files: BTreeMap::new(),
        });
        self.trim();
    }

    /// The turn of `prompt_uuid` never reached Claude: it is forgotten when it wrote nothing.
    pub(crate) fn cancel_turn(&mut self, prompt_uuid: &str) {
        if self.turns.back().is_some_and(|turn| {
            turn.prompt_uuid.as_deref() == Some(prompt_uuid) && turn.files.is_empty()
        }) {
            self.turns.pop_back();
        }
    }

    /// Whether `file` (as a tool input names it) is a memory file.
    pub(crate) fn names_memory_file(&self, file: &str) -> bool {
        self.dir
            .as_deref()
            .is_some_and(|dir| relative_markdown(dir, file).is_some())
    }

    /// Records a successful tool result (`tool_use_result`) of the current turn.
    pub(crate) fn record_result(&mut self, result: &Value) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        match trace_result(result) {
            Some(Ok(TracedWrite {
                file,
                before,
                after,
            })) => {
                if let Some(relative) = relative_markdown(&dir, &file) {
                    self.record(relative, FileTrace::Traced { before, after });
                }
            }
            Some(Err(file)) => self.record_untraceable(&file),
            None => {}
        }
    }

    /// Records a write to `file` the journal could not follow (when it names a memory file).
    pub(crate) fn record_untraceable(&mut self, file: &str) {
        let Some(relative) = self
            .dir
            .as_deref()
            .and_then(|dir| relative_markdown(dir, file))
        else {
            return;
        };
        self.record(relative, FileTrace::Untraceable);
    }

    /// Records the result of a call that wrote `file`: Claude's structured result when it names that
    /// same file, otherwise the write is untraceable (a rollback then keeps the file).
    pub(crate) fn record_write(&mut self, file: &str, structured: Option<&Value>) {
        match structured {
            Some(result) if result.get("filePath").and_then(Value::as_str) == Some(file) => {
                self.record_result(result)
            }
            _ => self.record_untraceable(file),
        }
    }

    /// A subagent announced a `Write` / `Edit` of `file` (its frames may carry no structured result).
    pub(crate) fn note_pending(&mut self, tool_use_id: &str, file: &str) {
        if !self.names_memory_file(file) {
            return;
        }
        if self.pending.len() >= MAX_PENDING {
            self.record_untraceable(file);
            return;
        }
        self.pending.insert(tool_use_id.to_owned(), file.to_owned());
    }

    /// The answer to an announced subagent write: nothing when it failed, else [Self::record_write].
    pub(crate) fn settle_pending(
        &mut self,
        tool_use_id: &str,
        is_error: bool,
        structured: Option<&Value>,
    ) {
        if let Some(file) = self.pending.remove(tool_use_id)
            && !is_error
        {
            self.record_write(&file, structured);
        }
    }

    fn record(&mut self, relative: PathBuf, trace: FileTrace) {
        if self.turns.is_empty() {
            self.turns.push_back(TurnTrace::default());
        }
        let Some(turn) = self.turns.back_mut() else {
            return;
        };
        let previous = turn.files.remove(&relative);
        let freed = previous.as_ref().map_or(0, FileTrace::bytes);
        let mut merged = match (previous, trace) {
            (None, trace) => trace,
            (Some(FileTrace::Untraceable), _) | (_, FileTrace::Untraceable) => {
                FileTrace::Untraceable
            }
            (Some(FileTrace::Traced { before, .. }), FileTrace::Traced { after, .. }) => {
                FileTrace::Traced { before, after }
            }
        };
        // One turn never holds more than the whole journal may: past that its writes are kept.
        let turn_bytes: usize = turn.files.values().map(FileTrace::bytes).sum();
        if turn_bytes.saturating_add(merged.bytes()) > MAX_JOURNAL_BYTES {
            merged = FileTrace::Untraceable;
        }
        self.bytes = self
            .bytes
            .saturating_sub(freed)
            .saturating_add(merged.bytes());
        turn.files.insert(relative, merged);
        self.trim();
    }

    fn trim(&mut self) {
        while self.turns.len() > MAX_TURNS
            || (self.bytes > MAX_JOURNAL_BYTES && self.turns.len() > 1)
        {
            if let Some(gone) = self.turns.pop_front() {
                let freed: usize = gone.files.values().map(FileTrace::bytes).sum();
                self.bytes = self.bytes.saturating_sub(freed);
            }
        }
        self.bytes = self
            .turns
            .iter()
            .flat_map(|turn| turn.files.values())
            .map(FileTrace::bytes)
            .sum();
    }

    /// The files a rollback from `prompt_uuid` considers (that turn and every later one), or None
    /// when the journal does not know the prompt or the memory folder.
    pub(crate) fn plan(&self, prompt_uuid: &str) -> Option<(PathBuf, Vec<FileUndo>)> {
        let dir = self.dir.clone()?;
        let start = self
            .turns
            .iter()
            .position(|turn| turn.prompt_uuid.as_deref() == Some(prompt_uuid))?;
        let mut files: BTreeMap<PathBuf, FileUndo> = BTreeMap::new();
        for turn in self.turns.iter().skip(start) {
            for (relative, trace) in &turn.files {
                let entry = files.entry(relative.clone());
                match (entry, trace) {
                    (
                        std::collections::btree_map::Entry::Vacant(slot),
                        FileTrace::Traced { before, after },
                    ) => {
                        slot.insert(FileUndo {
                            relative: relative.clone(),
                            before: before.clone(),
                            after: Some(after.clone()),
                        });
                    }
                    (std::collections::btree_map::Entry::Vacant(slot), FileTrace::Untraceable) => {
                        slot.insert(FileUndo {
                            relative: relative.clone(),
                            before: None,
                            after: None,
                        });
                    }
                    (
                        std::collections::btree_map::Entry::Occupied(mut slot),
                        FileTrace::Traced { after, .. },
                    ) => {
                        let undo = slot.get_mut();
                        if undo.after.is_some() {
                            undo.after = Some(after.clone());
                        }
                    }
                    (
                        std::collections::btree_map::Entry::Occupied(mut slot),
                        FileTrace::Untraceable,
                    ) => {
                        slot.get_mut().after = None;
                    }
                }
            }
        }
        Some((dir, files.into_values().collect()))
    }

    /// After a rollback from `prompt_uuid`: forgets the `settled` files (restored, deleted or
    /// already as before) in that turn and every later one, and the turns left with nothing. A kept
    /// file stays, so a later rollback tries it again; a forgotten one never stands for a write
    /// that no longer holds.
    pub(crate) fn forget_settled_from(&mut self, prompt_uuid: &str, settled: &[PathBuf]) {
        let Some(start) = self
            .turns
            .iter()
            .position(|turn| turn.prompt_uuid.as_deref() == Some(prompt_uuid))
        else {
            return;
        };
        let mut kept: Vec<TurnTrace> = self.turns.drain(start..).collect();
        for turn in &mut kept {
            turn.files.retain(|relative, _| !settled.contains(relative));
        }
        self.turns
            .extend(kept.into_iter().filter(|turn| !turn.files.is_empty()));
        self.trim();
    }
}

/// Runs a planned rollback on disk (or only decides, with `dry_run`), counts what happened, and
/// names the files it settled (restored, deleted, or already as before).
pub(crate) fn apply(
    dir: &Path,
    files: &[FileUndo],
    dry_run: bool,
) -> (RollbackSummary, Vec<PathBuf>) {
    let mut summary = RollbackSummary::default();
    let mut settled = Vec::new();
    let real_dir = match std::fs::canonicalize(dir) {
        Ok(real) if std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) => Some(real),
        _ => None,
    };
    for undo in files {
        let decision = match real_dir.as_deref() {
            Some(real) => match read_current(real, &undo.relative) {
                Ok(current) => decide(undo, current.as_deref()),
                Err(()) => Decision::Keep,
            },
            None => Decision::Keep,
        };
        let done = match (&decision, real_dir.as_deref(), undo.after.as_deref()) {
            (Decision::Restore(_) | Decision::Delete, _, _) if dry_run => true,
            (Decision::Restore(before), Some(real), Some(after)) => {
                settle(real, &undo.relative, after, Some(before))
            }
            (Decision::Delete, Some(real), Some(after)) => {
                settle(real, &undo.relative, after, None)
            }
            (Decision::Restore(_) | Decision::Delete, _, _) => false,
            (Decision::Unchanged | Decision::Keep, _, _) => true,
        };
        match (decision, done) {
            (Decision::Unchanged, _) => summary.unchanged += 1,
            (Decision::Restore(_), true) => summary.restored += 1,
            (Decision::Delete, true) => summary.deleted += 1,
            _ => {
                summary.kept += 1;
                continue;
            }
        }
        settled.push(undo.relative.clone());
    }
    (summary, settled)
}

/// The target below the real memory folder, when every folder on the way is a real folder (no
/// link) and the target is missing or a regular file.
fn checked_target(real_dir: &Path, relative: &Path) -> Result<(PathBuf, bool), ()> {
    let mut at = real_dir.to_path_buf();
    let parts: Vec<_> = relative.components().collect();
    let Some((leaf, folders)) = parts.split_last() else {
        return Err(());
    };
    for folder in folders {
        let Component::Normal(name) = folder else {
            return Err(());
        };
        at.push(name);
        if !std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return Err(());
        }
    }
    let Component::Normal(name) = leaf else {
        return Err(());
    };
    at.push(name);
    match std::fs::symlink_metadata(&at) {
        Ok(meta) if meta.is_file() => Ok((at, true)),
        Ok(_) => Err(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((at, false)),
        Err(_) => Err(()),
    }
}

/// The text of a regular file no larger than [MAX_IMAGE_BYTES] (never through a link).
fn read_regular(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES as u64 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn read_current(real_dir: &Path, relative: &Path) -> Result<Option<String>, ()> {
    let (target, exists) = checked_target(real_dir, relative)?;
    if !exists {
        return Ok(None);
    }
    read_regular(&target).map(Some).ok_or(())
}

/// Undoes one file without losing a write that lands meanwhile: sessions of one project share the
/// folder, so another thread may write between the decision and the change. The file is first moved
/// aside with one rename, the exact file moved is checked against what the undone writes left, and
/// only then dropped (`before` None) or replaced by `before`. A moved file that no longer matches goes
/// back, and nothing is ever put over a file that appeared at the path in the meantime.
fn settle(real_dir: &Path, relative: &Path, after: &str, before: Option<&str>) -> bool {
    let Ok((target, exists)) = checked_target(real_dir, relative) else {
        return false;
    };
    if !exists {
        // Gone since it was read: a deletion is done; a restore would resurrect it, so keep.
        return before.is_none();
    }
    let Some(parent) = target.parent() else {
        return false;
    };
    let aside = parent.join(format!(".goat-memory-aside-{}.tmp", crate::util::uuid()));
    if std::fs::rename(&target, &aside).is_err() {
        return false;
    }
    if !read_regular(&aside).is_some_and(|moved| same(&moved, after)) {
        // Changed since it was read: put it back, or keep it beside a file that took its place.
        if place(&aside, &target).is_err() {
            let kept = target.with_extension(format!("conflict-{}.md", crate::util::uuid()));
            let _ = std::fs::rename(&aside, kept);
        }
        return false;
    }
    let replaced = match before {
        None => true,
        Some(text) => write_new(parent, text).is_some_and(|temp| {
            let placed = place(&temp, &target).is_ok();
            if !placed {
                let _ = std::fs::remove_file(&temp);
            }
            placed
        }),
    };
    if replaced {
        // The file moved aside held exactly what the undone writes left.
        let _ = std::fs::remove_file(&aside);
    } else if place(&aside, &target).is_err() {
        // The replacement could not be written: the moved file goes back, so the path holds what
        // it held and a later rewind can try again. A file that took the path keeps it.
        let kept = target.with_extension(format!("conflict-{}.md", crate::util::uuid()));
        let _ = std::fs::rename(&aside, kept);
    }
    replaced
}

/// Puts `from` at `to` only while nothing is there: a hard link (refused when `to` exists), then
/// `from` goes. A volume without hard links gets a copy into a file created only if none is there
/// (never a rename, which would replace a file that appeared in between).
fn place(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::io::Write;
    match std::fs::hard_link(from, to) {
        Ok(()) => {
            let _ = std::fs::remove_file(from);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            let bytes = std::fs::read(from)?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(to)?;
            if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
                // Never leave a cut copy at the memory's path; `from` still holds it all.
                drop(file);
                let _ = std::fs::remove_file(to);
                return Err(error);
            }
            let _ = std::fs::remove_file(from);
            Ok(())
        }
    }
}

/// A new temporary file in `parent` holding `text`, synced to disk.
fn write_new(parent: &Path, text: &str) -> Option<PathBuf> {
    use std::io::Write;
    #[cfg(test)]
    if tests::FAIL_WRITE_NEW.with(std::cell::Cell::get) {
        return None;
    }
    let temp = parent.join(format!(".goat-memory-restore-{}.tmp", crate::util::uuid()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        });
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        return None;
    }
    Some(temp)
}

#[cfg(test)]
#[path = "auto_memory_tests.rs"]
mod tests;
