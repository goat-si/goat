//! Read-only git addresses for file reads: git://status, git://show/<rev>:<path> and
//! git://diff/<base>..<head>.
//!
//! An address reads like a file of the workspace, with the same paging and limits, and never sees
//! more than the workspace folder, also when that folder is only a part of the repository. Git gets
//! a revision only once, to resolve it: every later command names full object ids. Files that hold
//! secrets by name and the host's own data are refused, or left out of a diff and a status. No
//! program the repository configures runs (filters, text conversion, external diff, hooks).
//!
//! Every page resolves its revision again. A diff starts with the full ids it compares: an address
//! with those stays the same text when a branch moves between two pages.

use std::ffi::OsString;
use std::process::Command;
use std::time::Duration;

use super::*;
use crate::files::ignore_rules::{
    GIT_OUTPUT_MAX, ReadFailure, read_command, run_read, run_read_within, with_git_deadline,
};

const SCHEME: &str = "git://";
const MAX_ADDRESS_BYTES: usize = 4096;
const MAX_REVISION_BYTES: usize = 256;
/// More files to leave out than this refuse the diff: each one is an argument of the git command.
const MAX_LEFT_OUT: usize = 200;
/// All git reads of one address, and the read that prints a diff.
const TOTAL: Duration = Duration::from_secs(60);
const PATCH: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Address<'a> {
    Status,
    Show { revision: &'a str, path: &'a str },
    Diff { base: &'a str, head: &'a str },
}

pub fn is_git_uri(value: &str) -> bool {
    value.starts_with(SCHEME)
}

/// The workspace-relative path a git://show address names, when the address is well formed.
pub fn show_path(uri: &str) -> Option<&str> {
    match parse(uri)? {
        Address::Show { path, .. } => Some(path),
        Address::Status | Address::Diff { .. } => None,
    }
}

fn parse(uri: &str) -> Option<Address<'_>> {
    if uri.len() > MAX_ADDRESS_BYTES || uri.contains('\\') || uri.chars().any(char::is_control) {
        return None;
    }
    let rest = uri.strip_prefix(SCHEME)?;
    if rest == "status" {
        return Some(Address::Status);
    }
    if let Some(range) = rest.strip_prefix("diff/") {
        let (base, head) = range.split_once("..")?;
        return (is_revision(base) && is_revision(head)).then_some(Address::Diff { base, head });
    }
    let (revision, path) = rest.strip_prefix("show/")?.split_once(':')?;
    (is_revision(revision) && is_plain_path(path)).then_some(Address::Show { revision, path })
}

/// A branch, tag or commit with ~ and ^ steps. The first character keeps it from being an option.
fn is_revision(value: &str) -> bool {
    value.len() <= MAX_REVISION_BYTES
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !value.contains("..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/~^-".contains(&b))
}

fn is_plain_path(value: &str) -> bool {
    value
        .split('/')
        .all(|name| !matches!(name, "" | "." | "..") && !name.eq_ignore_ascii_case(".git"))
}

/// Reads what uri names for the workspace cwd: the whole text, or one page of it with range.
/// Blocking: run on a blocking thread.
pub fn read(
    cwd: &str,
    uri: &str,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let address = parse(uri).ok_or(FileFailure::InvalidGitUri)?;
    let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
    let workspace = Workspace::open(&root, internal)?;
    let bytes = with_git_deadline(TOTAL, || match address {
        Address::Status => workspace.status(),
        Address::Show { revision, path } => workspace.show(revision, path),
        Address::Diff { base, head } => workspace.diff(base, head),
    })?;
    answer(&bytes, uri, range, escaped_budget)
}

/// The bytes as a file answer. They go through an unlinked temporary file, so pages, decoding and
/// limits are those of every other file read. Without a version nothing can be saved to an address.
fn answer(
    bytes: &[u8],
    uri: &str,
    range: Option<WorkspaceFileRange>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let mut file = tempfile::tempfile().or_else(failed)?;
    file.write_all(bytes).or_else(failed)?;
    file.rewind().or_else(failed)?;
    let shown = uri.to_owned();
    let read = match range {
        None => read_file::read_whole(&mut file, bytes.len() as u64, shown, escaped_budget),
        Some(range) => {
            let before = file.metadata().or_else(failed)?;
            read_file::read_page(&mut file, &before, range, shown, escaped_budget)
        }
    }?;
    Ok(WorkspaceFile {
        version: None,
        ..read
    })
}

/// The workspace folder in its repository.
struct Workspace {
    /// Canonical.
    root: PathBuf,
    /// The folder's path in the repository, ending in a slash, or empty.
    prefix: String,
    guard: InternalGuard,
}

impl Workspace {
    fn open(root: &Path, internal: Option<&Path>) -> Outcome<Self> {
        let root = fs::canonicalize(root).or_else(io_failed)?;
        let guard = InternalGuard::new(internal)?;
        if guard.is_blocked_resolved(&root) || is_worktrees_container(&root, internal) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        if policy::is_secret_path_strict(&root) {
            return Err(FileFailure::SensitivePathBlocked);
        }
        let mut ask = command(&root);
        ask.args(["rev-parse", "--is-inside-work-tree", "--show-prefix"]);
        let (code, out) = run_read(&mut ask, None).ok_or(FileFailure::OperationFailed)?;
        let out = String::from_utf8(out).map_err(|_| FileFailure::OperationFailed)?;
        let prefix = (code == 0)
            .then(|| out.strip_prefix("true\n"))
            .flatten()
            .ok_or(FileFailure::InvalidGitUri)?;
        let prefix = prefix.strip_suffix('\n').unwrap_or(prefix).to_owned();
        Ok(Self {
            root,
            prefix,
            guard,
        })
    }

    /// Why the workspace-relative path must not be shown, if so. A path of an old commit is judged
    /// by its name, as if it were in the folder now.
    fn refusal(&self, path: &Path) -> Option<FileFailure> {
        let absolute = self.root.join(path);
        let in_worktree =
            |path: &Path| self.guard.place_with_scope(path, None) == InternalPlace::Worktree;
        if self.guard.is_blocked_resolved(&absolute)
            || (in_worktree(&absolute) && !in_worktree(&self.root))
        {
            return Some(FileFailure::WorkspacePathOutsideRoot);
        }
        policy::is_secret_path_strict(&absolute).then_some(FileFailure::SensitivePathBlocked)
    }

    /// The full id of the commit a checked revision names.
    fn commit(&self, revision: &str) -> Outcome<String> {
        let mut ask = command(&self.root);
        ask.args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{revision}^{{commit}}"));
        let (code, out) = run_read(&mut ask, None).ok_or(FileFailure::OperationFailed)?;
        let id = String::from_utf8_lossy(&out).trim_end().to_owned();
        if code == 0 && is_object_id(&id) {
            Ok(id)
        } else {
            Err(FileFailure::InvalidGitUri)
        }
    }

    fn status(&self) -> Outcome<Vec<u8>> {
        let root = self.root.to_str().ok_or(FileFailure::OperationFailed)?;
        let list =
            crate::files::git_status::git_status(root).map_err(|_| FileFailure::OperationFailed)?;
        let mut text = String::new();
        let mut left_out = 0usize;
        for entry in &list.entries {
            if self.refusal(Path::new(&entry.path)).is_some() {
                left_out += 1;
                continue;
            }
            text.push_str(&format!(
                "{} {}\n",
                entry.status.as_str(),
                entry.path.escape_debug()
            ));
        }
        if text.is_empty() && left_out == 0 {
            text.push_str("No changes.\n");
        }
        if list.truncated {
            text.push_str("More changes are not listed.\n");
        }
        if list.degraded_reason.is_some() {
            text.push_str("New files were not looked for.\n");
        }
        Ok(with_left_out(left_out, text).into_bytes())
    }

    fn show(&self, revision: &str, path: &str) -> Outcome<Vec<u8>> {
        if let Some(refusal) = self.refusal(Path::new(path)) {
            return Err(refusal);
        }
        let commit = self.commit(revision)?;
        let mut list = command(&self.root);
        list.args(["--literal-pathspecs", "ls-tree", "-z", "--full-tree"])
            .args([commit.as_str(), "--"])
            .arg(format!("{}{path}", self.prefix));
        let (code, out) = run_read(&mut list, None).ok_or(FileFailure::OperationFailed)?;
        if code != 0 {
            return Err(FileFailure::OperationFailed);
        }
        // "<mode> <type> <id>\t<path>\0", or nothing.
        let entry = String::from_utf8_lossy(&out);
        let Some((entry, _)) = entry.split_once('\t') else {
            return Err(FileFailure::InvalidGitUri);
        };
        let fields: Vec<&str> = entry.split(' ').collect();
        let [mode, "blob", id] = fields[..] else {
            return Err(FileFailure::PathNotFile);
        };
        if !matches!(mode, "100644" | "100755" | "100664") {
            return Err(FileFailure::PathNotFile);
        }
        if !is_object_id(id) {
            return Err(FileFailure::OperationFailed);
        }
        let blob = |what: &str| {
            let mut read = command(&self.root);
            read.args(["cat-file", what, id]);
            run_read(&mut read, None)
                .filter(|(code, _)| *code == 0)
                .map(|(_, out)| out)
                .ok_or(FileFailure::OperationFailed)
        };
        let size = String::from_utf8_lossy(&blob("-s")?)
            .trim()
            .parse::<usize>();
        if size.or_else(failed)? > GIT_OUTPUT_MAX {
            return Err(FileFailure::TooLarge);
        }
        blob("blob")
    }

    fn diff(&self, base: &str, head: &str) -> Outcome<Vec<u8>> {
        let (base, head) = (self.commit(base)?, self.commit(head)?);
        let compare = |options: &[&str], exclusions: &[OsString]| {
            let mut diff = command(&self.root);
            diff.args(["--no-literal-pathspecs", "diff-tree", "-r", "-M"])
                .args(["--no-ext-diff", "--no-textconv", "--no-color", "--relative"])
                .args(options)
                .args([base.as_str(), head.as_str(), "--", "."])
                .args(exclusions);
            run_read_within(&mut diff, None, PATCH)
        };
        let names = match compare(&["-z", "--name-status"], &[]) {
            Ok((0, names)) => names,
            _ => return Err(FileFailure::OperationFailed),
        };
        let (exclusions, left_out) = self.exclusions(&names)?;
        let patch = match compare(&["-p"], &exclusions) {
            Ok((0, patch)) => patch,
            // The names of the same two commits were just read, so what failed is the size.
            Err(ReadFailure::Failed) => return Err(FileFailure::TooLarge),
            _ => return Err(FileFailure::OperationFailed),
        };
        // One line in another encoding must not hide the rest.
        let mut text: String = String::from_utf8_lossy(&patch)
            .chars()
            .map(|c| match c {
                '\t' | '\n' | '\r' => c,
                c if c.is_control() => char::REPLACEMENT_CHARACTER,
                c => c,
            })
            .collect();
        if text.is_empty() && left_out == 0 {
            text.push_str("No changes.\n");
        }
        let text = with_left_out(left_out, text);
        Ok(format!("Compared: {base}..{head}\n{text}").into_bytes())
    }

    /// The pathspecs that keep refused files out of a patch, and how many changes that leaves out.
    /// Both names of a renamed file go when one is refused: git would print the other one as a new
    /// file with the whole contents.
    fn exclusions(&self, names: &[u8]) -> Outcome<(Vec<OsString>, usize)> {
        let mut fields = names.split(|b| *b == 0).filter(|field| !field.is_empty());
        let mut exclusions = Vec::new();
        let mut left_out = 0usize;
        while let Some(status) = fields.next() {
            let count = if matches!(status[0], b'R' | b'C') {
                2
            } else {
                1
            };
            let paths: Vec<OsString> = (fields.by_ref().take(count))
                .map(os_path)
                .collect::<Outcome<_>>()?;
            if paths.len() != count {
                return Err(FileFailure::OperationFailed);
            }
            if paths
                .iter()
                .all(|path| self.refusal(Path::new(path)).is_none())
            {
                continue;
            }
            left_out += 1;
            for path in paths {
                let mut pathspec = OsString::from(":(exclude,literal)");
                pathspec.push(path);
                exclusions.push(pathspec);
            }
            if exclusions.len() > MAX_LEFT_OUT {
                return Err(FileFailure::TooLarge);
            }
        }
        Ok((exclusions, left_out))
    }
}

/// worktrees/ and worktrees/<project> of the data folder hold workspaces and are none themselves.
fn is_worktrees_container(root: &Path, internal: Option<&Path>) -> bool {
    let Some(data) = internal.and_then(|internal| fs::canonicalize(internal).ok()) else {
        return false;
    };
    root.strip_prefix(data.join(MANAGED_WORKTREES))
        .is_ok_and(|rest| rest.components().count() < 2)
}

fn with_left_out(count: usize, text: String) -> String {
    match count {
        0 => text,
        1 => format!("1 change is left out: a protected file.\n{text}"),
        count => format!("{count} changes are left out: protected files.\n{text}"),
    }
}

fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(unix)]
fn os_path(bytes: &[u8]) -> Outcome<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
fn os_path(bytes: &[u8]) -> Outcome<OsString> {
    String::from_utf8(bytes.to_vec())
        .map(OsString::from)
        .or_else(failed)
}

/// The hardened git of the Files reads, also deaf to replacement objects and to pathspec settings
/// of the environment, which can turn an exclusion into a plain path.
fn command(root: &Path) -> Command {
    let mut command = read_command(root);
    for name in [
        "GIT_LITERAL_PATHSPECS",
        "GIT_GLOB_PATHSPECS",
        "GIT_NOGLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS",
    ] {
        command.env_remove(name);
    }
    command.env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

#[cfg(test)]
#[path = "git_uri_tests.rs"]
mod tests;
