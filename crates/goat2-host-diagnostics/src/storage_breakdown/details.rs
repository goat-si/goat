//! Parts of the data folder a person asks about by name: build output in worktrees, checkpoints,
//! artifacts and what Pen keeps. They stand beside the categories: some are already in one of them
//! ([DetailUsage::in_total]), so nothing is ever added up twice. Read-only, and never through a link.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::{TraversalLimits, is_symlink_or_reparse};

/// The first bytes of a "CACHEDIR.TAG" (bford.info/cachedir).
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
/// How deep below "worktrees/" build output is looked for.
const OUTPUT_DEPTH: usize = 8;

/// Logical bytes of one part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailUsage {
    pub bytes: u64,
    pub file_count: u64,
    /// These bytes are also in one of the categories, and so in the total.
    pub in_total: bool,
    /// Not everything was read.
    pub truncated: bool,
}

struct Walk {
    deadline: Instant,
    left: usize,
}

impl Walk {
    fn spent(&mut self) -> bool {
        if self.left == 0 || Instant::now() >= self.deadline {
            return true;
        }
        self.left -= 1;
        false
    }

    /// Adds everything in "root".
    fn add(&mut self, root: &Path, usage: &mut DetailUsage) {
        let mut stack = vec![root.to_path_buf()];
        while let Some(folder) = stack.pop() {
            for (path, meta) in children(&folder, usage) {
                if self.spent() {
                    usage.truncated = true;
                    return;
                }
                if meta.is_dir() {
                    stack.push(path);
                } else if meta.is_file() {
                    usage.bytes = usage.bytes.saturating_add(meta.len());
                    usage.file_count += 1;
                }
            }
        }
    }

    /// Adds the folders below "root" a build tool marked as its own.
    fn add_outputs(&mut self, root: &Path, usage: &mut DetailUsage) {
        let mut stack = vec![(root.to_path_buf(), 0usize)];
        while let Some((folder, depth)) = stack.pop() {
            for (path, meta) in children(&folder, usage) {
                if self.spent() {
                    usage.truncated = true;
                    return;
                }
                let name = path.file_name().map(|name| name.to_string_lossy());
                let skip = matches!(name.as_deref(), Some(".git" | "node_modules") | None);
                if !meta.is_dir() || skip {
                    continue;
                }
                if is_output(&path) {
                    self.add(&path, usage);
                } else if depth < OUTPUT_DEPTH {
                    stack.push((path, depth + 1));
                }
            }
        }
    }
}

/// The entries of a real folder, links left out.
fn children(folder: &Path, usage: &mut DetailUsage) -> Vec<(PathBuf, fs::Metadata)> {
    match fs::symlink_metadata(folder) {
        Ok(meta) if meta.is_dir() && !is_symlink_or_reparse(&meta) => {}
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            usage.truncated = true;
            return Vec::new();
        }
        _ => return Vec::new(),
    }
    let Ok(entries) = fs::read_dir(folder) else {
        usage.truncated = true;
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            (!is_symlink_or_reparse(&meta)).then(|| (entry.path(), meta))
        })
        .collect()
}

fn is_output(folder: &Path) -> bool {
    let is_file = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
    if folder.ends_with(".build") {
        return is_file(&folder.join("workspace-state.json"));
    }
    let tag = folder.join("CACHEDIR.TAG");
    let mut head = [0u8; CACHE_TAG.len()];
    is_file(&tag)
        && fs::File::open(tag)
            .and_then(|mut file| file.read_exact(&mut head))
            .is_ok()
        && head == *CACHE_TAG
}

pub(super) fn scan(data_dir: &Path, limits: TraversalLimits) -> BTreeMap<String, DetailUsage> {
    let mut walk = Walk {
        deadline: Instant::now() + limits.max_duration,
        left: limits.max_entries,
    };
    let part = |in_total| DetailUsage {
        in_total,
        ..DetailUsage::default()
    };
    // The small ones first: a time limit then only cuts the build output short.
    let mut artifacts = part(false);
    walk.add(&data_dir.join("artifacts"), &mut artifacts);
    let mut pen = part(false);
    for folder in ["pen", "mesh"] {
        walk.add(&data_dir.join(folder), &mut pen);
    }
    let mut checkpoints = part(true);
    for (thread, _) in children(&data_dir.join("threads"), &mut checkpoints) {
        walk.add(&thread.join("checkpoints"), &mut checkpoints);
    }
    let mut outputs = part(true);
    walk.add_outputs(&data_dir.join("worktrees"), &mut outputs);
    BTreeMap::from([
        ("artifacts".to_owned(), artifacts),
        ("build_outputs".to_owned(), outputs),
        ("checkpoints".to_owned(), checkpoints),
        ("pen_state".to_owned(), pen),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn parts_are_named_and_only_marked_folders_are_build_output() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(&root.join("artifacts/blobs/a"), &[0; 10]);
        put(&root.join("pen/daemon.log"), &[0; 20]);
        put(&root.join("mesh/cache.json"), &[0; 5]);
        put(&root.join("threads/t1/checkpoints/i"), &[0; 7]);
        put(&root.join("threads/t1/goat.jsonl"), &[0; 900]);
        let wt = root.join("worktrees/project/branch");
        let tag = [CACHE_TAG, b"\n"].concat();
        put(&wt.join("target/CACHEDIR.TAG"), &tag);
        put(&wt.join("target/debug/deps/app"), &[0; 1000]);
        put(&wt.join("other/target/data"), &[0; 5000]);
        put(&wt.join("node_modules/x/CACHEDIR.TAG"), &tag);
        put(&wt.join("ios/.build/workspace-state.json"), &[0; 2]);
        put(&wt.join("ios/.build/arm64/debug/o"), &[0; 30]);
        let found = scan(root, TraversalLimits::default());
        let of = |name: &str| {
            (
                found[name].bytes,
                found[name].file_count,
                found[name].in_total,
            )
        };
        assert_eq!(of("artifacts"), (10, 1, false));
        assert_eq!(of("pen_state"), (25, 2, false));
        assert_eq!(of("checkpoints"), (7, 1, true));
        assert_eq!(of("build_outputs"), (1032 + tag.len() as u64, 4, true));
        assert!(found.values().all(|part| !part.truncated));
        let few = TraversalLimits {
            max_entries: 6,
            ..TraversalLimits::default()
        };
        assert!(scan(root, few)["build_outputs"].truncated);
        // A folder that is not there is no error.
        let empty = scan(&root.join("missing"), TraversalLimits::default());
        assert!(
            empty
                .values()
                .all(|part| part.bytes == 0 && !part.truncated)
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        put(&outside.path().join("big"), &[0; 5000]);
        put(&dir.path().join("artifacts/a"), &[0; 1]);
        std::os::unix::fs::symlink(outside.path(), dir.path().join("artifacts/away")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("pen")).unwrap();
        let found = scan(dir.path(), TraversalLimits::default());
        assert_eq!(found["artifacts"].bytes, 1);
        assert_eq!(found["pen_state"].bytes, 0);
    }
}
