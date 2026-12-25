//! Git's own folder of a work tree.
//!
//! The index of a linked worktree lies in the repository, at `<repository>/worktrees/<name>`, and a file named `.git` in
//! the work tree says where that is. An agent can write another path into that file, and GOAT would then copy an index
//! from there, or write one. So the folder counts only when it names this work tree in return and lies in the repository
//! it says it belongs to.
//!
//! An agent that can write to another repository can prepare a folder there that passes this. It learns nothing from
//! that, because it can read what it can write. A caller that knows the repository names it, and then only that one counts.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::{Access, Checked, CheckedRoot, DataFolderGuard, FolderRefusal, is_missing};
use crate::anchored::{EntryKind, PlaceId};

/// Far above the longest path such a file can name.
const MAX_BYTES: u64 = 16 * 1024;

impl DataFolderGuard {
    /// Git's own folder of `work_tree`, checked and held like a root of its own: `.git` itself in an ordinary repository,
    /// and the folder in the repository for a linked worktree. The index is the file `index` in it, and the shared part
    /// of a split index lies beside that.
    ///
    /// `repository` is the one the work tree must belong to, as its folder or its `.git`. None when the caller does not
    /// know. Submodules and folders made with `--separate-git-dir` are refused, because nothing in them names the work
    /// tree in a way that could be checked here.
    pub fn git_folder(
        &self,
        work_tree: &CheckedRoot,
        repository: Option<&Path>,
    ) -> Checked<CheckedRoot> {
        let entry = work_tree.folder.entry(OsStr::new(".git"))?;
        let entry = entry.ok_or(FolderRefusal::Missing)?;
        let (folder, common) = match entry.kind {
            EntryKind::Folder => {
                let folder = self.hold_root(&work_tree.path.join(".git"))?;
                let id = folder.folder.id()?;
                if id != entry.id {
                    return Err(FolderRefusal::Changed);
                }
                (folder, id)
            }
            EntryKind::File => self.linked_git_folder(work_tree)?,
            EntryKind::Link => return Err(FolderRefusal::Link),
            EntryKind::Other => return Err(FolderRefusal::NotItsGitFolder),
        };
        if let Some(repository) = repository
            && !is_at(repository, &common)?
            && !is_at(&repository.join(".git"), &common)?
        {
            return Err(FolderRefusal::NotItsGitFolder);
        }
        Ok(folder)
    }

    /// The folder that the `.git` file of a linked worktree names, and the repository it lies in.
    fn linked_git_folder(&self, work_tree: &CheckedRoot) -> Checked<(CheckedRoot, PlaceId)> {
        let text = self.line_in(work_tree, ".git")?;
        let named = (text.strip_prefix(b"gitdir: ")).ok_or(FolderRefusal::NotItsGitFolder)?;
        let folder = self.check_root(&path_from(&work_tree.path, named)?)?;

        let back = path_from(&folder.path, &self.git_line_in(&folder, "gitdir")?)?;
        let names_it = back.file_name() == Some(OsStr::new(".git"))
            && match back.parent() {
                Some(parent) => is_at(parent, &work_tree.folder.id()?)?,
                None => false,
            };
        let common = path_from(&folder.path, &self.git_line_in(&folder, "commondir")?)?;
        let is_in_worktrees = (folder.path.parent())
            .is_some_and(|parent| parent.file_name() == Some(OsStr::new("worktrees")));
        // The folder itself, `worktrees` and the repository.
        let levels = folder.folder.levels()?;
        match levels.into_iter().nth(2) {
            Some(repository) if names_it && is_in_worktrees && is_at(&common, &repository)? => {
                Ok((folder, repository))
            }
            _ => Err(FolderRefusal::NotItsGitFolder),
        }
    }

    /// [Self::line_in] for a file that every folder of a linked worktree has.
    fn git_line_in(&self, root: &CheckedRoot, name: &str) -> Checked<Vec<u8>> {
        self.line_in(root, name).map_err(|refusal| match refusal {
            FolderRefusal::Missing => FolderRefusal::NotItsGitFolder,
            other => other,
        })
    }

    /// The only line of a small file, without its end.
    fn line_in(&self, root: &CheckedRoot, name: &str) -> Checked<Vec<u8>> {
        let mut file = self.open_in(root, Path::new(name), Access::Read)?;
        let mut line = Vec::new();
        file.file().take(MAX_BYTES + 1).read_to_end(&mut line)?;
        while matches!(line.last(), Some(b'\n' | b'\r')) {
            line.pop();
        }
        if line.is_empty() || line.len() as u64 > MAX_BYTES || line.iter().any(u8::is_ascii_control)
        {
            return Err(FolderRefusal::NotItsGitFolder);
        }
        Ok(line)
    }
}

/// Whether `path` leads to the folder `id`.
fn is_at(path: &Path, id: &PlaceId) -> Checked<bool> {
    match PlaceId::of(path) {
        Ok(found) => Ok(found == *id),
        Err(err) if is_missing(&err) => Ok(false),
        Err(err) => Err(err.into()),
    }
}

/// A path as git writes it, from `folder` when it is a relative one.
fn path_from(folder: &Path, bytes: &[u8]) -> Checked<PathBuf> {
    #[cfg(unix)]
    let path: &OsStr = std::os::unix::ffi::OsStrExt::from_bytes(bytes);
    #[cfg(not(unix))]
    let path = std::str::from_utf8(bytes).map_err(|_| FolderRefusal::NotItsGitFolder)?;
    Ok(folder.join(path))
}
