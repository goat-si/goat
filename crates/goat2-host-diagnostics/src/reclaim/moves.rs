//! Moves an entry aside, checks it there and deletes it, so that a host that stops halfway loses nothing.

use std::path::{Path, PathBuf};

use super::Found;
use super::tree::{self, NotRemoved, Reads, Tree};

/// Where entries came from while they are checked again ([Moves]).
pub(super) const MOVES_FILE: &str = "storage-reclaim-moves.json";

/// Where the parts of the entry being checked came from, on disk before the first is moved. A host
/// that stops during the check leaves this file, and the next pass puts them back; whatever is aside
/// without it was checked and goes.
pub(super) struct Moves(pub(super) PathBuf);

impl Moves {
    pub(super) fn of(data_dir: &Path) -> Self {
        Self(data_dir.join(MOVES_FILE))
    }

    pub(super) fn write(&self, moves: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
        // An earlier note still says where something belongs.
        if std::fs::symlink_metadata(&self.0).is_ok() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        goat2_host_kit::durable_fs::write_file_atomic(&self.0, &serde_json::to_vec(moves)?)
    }

    fn clear(&self) -> std::io::Result<()> {
        std::fs::remove_file(&self.0)
    }

    /// Puts back what an earlier host was still checking. False when that is not done: then what is
    /// aside may be unchecked, and must stay.
    pub(super) fn undo(&self) -> bool {
        let raw = match std::fs::read(&self.0) {
            Ok(raw) => raw,
            Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
        };
        let done = serde_json::from_slice::<Vec<(PathBuf, PathBuf)>>(&raw)
            .map_err(std::io::Error::other)
            .and_then(|moves| {
                for (aside, path) in &moves {
                    if is_there(aside) {
                        tree::put_back_creating_parents(aside, path)?;
                    }
                }
                if moves.iter().any(|(aside, _)| is_there(aside)) {
                    return Err(std::io::Error::other("an entry could not go back"));
                }
                self.clear()
            });
        if let Err(error) = &done {
            tracing::warn!(%error, "the storage cleanup could not close an earlier check");
        }
        done.is_ok()
    }
}

fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// All parts of one entry, or why it stays. Every part is moved aside and checked before the first is
/// deleted: a conversation used meanwhile gets all of its files back.
pub(super) fn remove_all(entry: &Found, reads: Reads, moves: &Moves) -> Result<(), &'static str> {
    let parts = &entry.candidate.parts;
    let planned: Vec<(PathBuf, PathBuf)> = parts
        .iter()
        .map(|(path, root)| (tree::aside_name(root), path.clone()))
        .collect();
    if let Err(error) = moves.write(&planned) {
        tracing::warn!(%error, "a storage cleanup entry stays: its place could not be noted");
        return Err("failed");
    }
    let checked = check_aside(&planned, &entry.trees, reads);
    if checked.is_err() && planned.iter().any(|(aside, _)| is_there(aside)) {
        // One could not go back. The note stays, so that it is tried again and never deleted.
        return Err("failed");
    }
    if let Err(error) = moves.clear() {
        // The next pass would put back what this one deletes.
        tracing::warn!(%error, "a storage cleanup entry stays");
        if checked.is_ok() {
            for (aside, path) in &planned {
                tree::put_back(aside, path);
            }
        }
        return Err("failed");
    }
    checked?;
    let mut result = Ok(());
    for ((aside, _), (_, root)) in planned.iter().zip(parts) {
        // What is left keeps its private name, and the next pass deletes it.
        if let Err(error) = tree::delete_aside(aside, root) {
            tracing::warn!(%error, "a storage cleanup entry was not deleted completely");
            result = Err("failed");
        }
    }
    result
}

/// Moves every part to its private name and checks it there; all go back when one cannot stay.
fn check_aside(
    planned: &[(PathBuf, PathBuf)],
    trees: &[Tree],
    reads: Reads,
) -> Result<(), &'static str> {
    for (at, ((aside, path), tree)) in planned.iter().zip(trees).enumerate() {
        let why = match tree::set_aside(path, aside, tree, reads) {
            Ok(()) => continue,
            Err(NotRemoved::Changed) => "used_meanwhile",
            Err(NotRemoved::Failed(error)) => {
                tracing::warn!(%error, "a storage cleanup entry could not be moved aside");
                "failed"
            }
        };
        for (aside, path) in &planned[..at] {
            tree::put_back(aside, path);
        }
        return Err(why);
    }
    Ok(())
}
