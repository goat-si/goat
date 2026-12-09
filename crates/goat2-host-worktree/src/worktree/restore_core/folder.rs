//! Set-aside leftover folder handling (v1 `setAsideFolder.ts`).

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderContents {
    Absent,
    Checkout,
    Empty,
    Leftovers,
    Files,
}

pub fn inspect_folder_contents(worktree_path: &Path) -> FolderContents {
    if !worktree_path.exists() {
        return FolderContents::Absent;
    }
    if worktree_path.join(".git").exists() {
        return FolderContents::Checkout;
    }
    let Ok(read_dir) = std::fs::read_dir(worktree_path) else {
        return FolderContents::Checkout;
    };
    let mut count = 0usize;
    let mut all_leftovers = true;
    for entry in read_dir {
        let Ok(entry) = entry else {
            return FolderContents::Checkout;
        };
        count += 1;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let is_leftover_name = LEFTOVER_ENTRIES.iter().any(|allowed| *allowed == name_str);
        let is_dir = std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir());
        if !(is_leftover_name && is_dir) {
            all_leftovers = false;
        }
    }
    if count == 0 {
        FolderContents::Empty
    } else if all_leftovers {
        FolderContents::Leftovers
    } else {
        FolderContents::Files
    }
}

pub fn set_aside_sentence(set_aside_path: &Path) -> String {
    format!(
        "The files that were in the folder are now in {}.",
        set_aside_path.display()
    )
}

pub fn move_leftovers_aside(worktree_path: &Path) -> Result<PathBuf, String> {
    let parent = worktree_path
        .parent()
        .ok_or_else(|| "worktree path has no parent directory".to_string())?;
    let base = worktree_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worktree".into());
    let stamp = chrono::Utc::now().format("%Y-%m-%dT%H-%M-%SZ");
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
    let target = parent.join(format!("{base}-set-aside-{stamp}-{suffix}"));
    std::fs::rename(worktree_path, &target).map_err(|e| {
        format!(
            "GOAT couldn't move the leftover folder at {} aside: {e}",
            worktree_path.display()
        )
    })?;
    Ok(target)
}

pub fn put_back_set_aside(worktree_path: &Path, set_aside_path: &Path) -> bool {
    if worktree_path.exists() && std::fs::remove_dir(worktree_path).is_err() {
        return false;
    }
    std::fs::rename(set_aside_path, worktree_path).is_ok()
}
