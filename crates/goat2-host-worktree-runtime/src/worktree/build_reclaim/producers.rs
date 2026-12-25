//! Build output a tool provably made, and only the parts it makes again: Cargo's debug profiles and
//! SwiftPM's debug folders. A folder's name or git ignoring it proves nothing (someone can keep a
//! database in an ignored "target/"), so each output needs a tracked manifest beside it, the tool's
//! own mark, and real folders on the whole way. Everything else in it (release profiles, loose files,
//! other folders) is never listed here, so it is never removed.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Cargo's lock files of one profile folder; a running build holds at least one.
pub const CARGO_LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];
/// Without ".fingerprint" Cargo builds the rest again, so it goes first ([super::remove]).
pub const FINGERPRINT: &str = ".fingerprint";
const CARGO_PARTS: [&str; 5] = [FINGERPRINT, "deps", "build", "incremental", "examples"];
/// The first bytes of a "CACHEDIR.TAG" (bford.info/cachedir).
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
/// The name a part has while it is checked a last time and deleted.
pub const ASIDE_PREFIX: &str = ".goat-aside-";
const MAX_OUTPUTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Its lock files tell whether a build runs.
    Cargo,
    /// No lock is known to tell that.
    SwiftPm,
}

/// One folder a tool builds into and the parts of it that may go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub tool: Tool,
    /// The output's top folder, relative to the worktree ("target", "apps/ios/.build"): what git
    /// must ignore.
    pub root: String,
    /// The real folder that holds the parts.
    pub folder: PathBuf,
    /// Names directly in [Self::folder].
    pub parts: Vec<String>,
    /// Parts a stopped host had moved aside.
    pub leftovers: Vec<String>,
}

/// Git's pathspecs for the manifests [find] takes.
pub const MANIFESTS: [&str; 2] = [":(glob)**/Cargo.toml", ":(glob)**/Package.swift"];

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

/// "relative" below "worktree" when every step is a real folder (no link, no "..").
fn real_folder(worktree: &Path, relative: &Path) -> Option<PathBuf> {
    let mut path = worktree.to_path_buf();
    for step in relative.components() {
        let std::path::Component::Normal(name) = step else {
            return None;
        };
        path.push(name);
        if !is_real_dir(&path) {
            return None;
        }
    }
    Some(path)
}

fn is_tagged(folder: &Path) -> bool {
    let tag = folder.join("CACHEDIR.TAG");
    let mut head = [0u8; CACHE_TAG.len()];
    is_real_file(&tag)
        && fs::File::open(tag)
            .and_then(|mut file| file.read_exact(&mut head))
            .is_ok()
        && head == *CACHE_TAG
}

/// Names of the real folders in "folder", sorted.
fn folders(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn output(tool: Tool, root: &str, folder: PathBuf, parts: &[&str]) -> Option<Output> {
    let found = Output {
        tool,
        root: root.to_owned(),
        parts: parts
            .iter()
            .filter(|part| is_real_dir(&folder.join(part)))
            .map(|part| (*part).to_owned())
            .collect(),
        leftovers: folders(&folder)
            .into_iter()
            .filter(|name| name.starts_with(ASIDE_PREFIX))
            .collect(),
        folder,
    };
    (!found.parts.is_empty() || !found.leftovers.is_empty()).then_some(found)
}

fn cargo(root: &str, target: &Path) -> Vec<Output> {
    if !is_tagged(target) {
        return Vec::new();
    }
    // "target/debug", and "target/<triple>/debug" of a build for another platform.
    std::iter::once(target.join("debug"))
        .chain(
            folders(target)
                .into_iter()
                .filter(|name| name.contains('-') && !name.starts_with('.'))
                .map(|name| target.join(name).join("debug")),
        )
        .filter(|profile| is_real_dir(profile) && is_real_file(&profile.join(CARGO_LOCKS[0])))
        .filter_map(|profile| output(Tool::Cargo, root, profile, &CARGO_PARTS))
        .collect()
}

fn swift(root: &str, build: &Path) -> Vec<Output> {
    if !is_real_file(&build.join("workspace-state.json")) {
        return Vec::new();
    }
    folders(build)
        .into_iter()
        .filter(|name| name.contains('-') && !name.starts_with('.'))
        .filter_map(|triple| output(Tool::SwiftPm, root, build.join(triple), &["debug"]))
        .collect()
}

/// Reads the outputs of one tool from its top folder (its name in the worktree, its path).
type Look = fn(&str, &Path) -> Vec<Output>;

/// The outputs beside "manifests" (tracked files, relative to "worktree", from git). "worktree" must
/// be its real path.
pub fn find(worktree: &Path, manifests: &[String]) -> Vec<Output> {
    let mut found = Vec::new();
    for manifest in manifests {
        let manifest = Path::new(manifest);
        let (Some(folder), Some(name)) = (manifest.parent(), manifest.file_name()) else {
            continue;
        };
        let (built, look): (&str, Look) = match name.to_str() {
            Some("Cargo.toml") => ("target", cargo),
            Some("Package.swift") => (".build", swift),
            _ => continue,
        };
        let relative = folder.join(built);
        let (Some(root), Some(path)) = (relative.to_str(), real_folder(worktree, &relative)) else {
            continue;
        };
        found.extend(look(root, &path));
        if found.len() >= MAX_OUTPUTS {
            found.truncate(MAX_OUTPUTS);
            break;
        }
    }
    found
}

/// The newest change in the top levels of an output: its lock files, each part and what lies directly
/// in a part. A build writes there. Not the folder that holds the parts: this cleanup itself renames
/// in it, and what it left would look new. None when a part cannot be read.
pub fn newest_change(output: &Output) -> Option<SystemTime> {
    let changed = |path: &Path| {
        fs::symlink_metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    };
    let mut newest = SystemTime::UNIX_EPOCH;
    for lock in CARGO_LOCKS {
        if let Some(at) = changed(&output.folder.join(lock)) {
            newest = newest.max(at);
        }
    }
    for part in &output.parts {
        let part = output.folder.join(part);
        newest = newest.max(changed(&part)?);
        for entry in fs::read_dir(&part).ok()? {
            // DirEntry::metadata never follows a link.
            let at = entry.and_then(|entry| entry.metadata()?.modified()).ok()?;
            newest = newest.max(at);
        }
    }
    Some(newest)
}
