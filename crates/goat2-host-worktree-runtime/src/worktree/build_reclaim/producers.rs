//! Build output a tool provably made, and only the parts it makes again: Cargo's profile folders and
//! SwiftPM's debug folders. A folder's name or git ignoring it proves nothing (someone can keep a
//! database in an ignored "target/"), so each output needs a tracked manifest beside it, the tool's
//! own mark, and real folders on the whole way. Everything else in it (loose files, other folders) is
//! never listed here, so it is never removed.
//!
//! A debug profile goes with the programs Cargo puts beside its parts. Any other profile keeps them:
//! somebody may have built it for the program, and only what Cargo needs to make it again goes.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::packages::Project;

/// Cargo's lock files of one profile folder; a running build holds at least one.
pub const CARGO_LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];
/// Without ".fingerprint" Cargo builds the rest again, so it goes first ([super::remove]).
pub const FINGERPRINT: &str = ".fingerprint";
const CARGO_PARTS: [&str; 5] = [FINGERPRINT, "deps", "build", "incremental", "examples"];
/// Those of a release: its examples are finished programs.
const RELEASE_PARTS: [&str; 4] = [FINGERPRINT, "deps", "build", "incremental"];
/// The first bytes of a "CACHEDIR.TAG" (bford.info/cachedir).
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
/// The name a part has while it is checked a last time and deleted.
pub const ASIDE_PREFIX: &str = ".goat-aside-";
const MAX_OUTPUTS: usize = 64;
/// SwiftPM's folder for everything since Swift 6, below ".build".
const SWIFT_OUT: &str = "out";
/// Where its build system keeps its own database, below [SWIFT_OUT].
const SWIFT_BUILD_DATA: &str = "Intermediates.noindex/XCBuildData";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// The "debug" profile. Its lock files tell whether a build runs.
    Cargo,
    /// Any other profile of Cargo ("release", "release-mobile"): the finished programs stay.
    CargoRelease,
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
    /// Finished programs and libraries beside the parts, at the very paths Cargo writes them to.
    /// Cargo 1.95 copies them there on macOS, so no link to a part gives them away.
    pub programs: Vec<String>,
    /// Parts a stopped host had moved aside.
    pub leftovers: Vec<String>,
}

/// Git's pathspecs for the manifests [find] takes.
pub const MANIFESTS: [&str; 2] = [":(glob)**/Cargo.toml", ":(glob)**/Package.swift"];

pub(super) fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

pub(super) fn is_real_file(path: &Path) -> bool {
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

fn output(
    tool: Tool,
    root: &str,
    folder: PathBuf,
    parts: &[&str],
    programs: Vec<String>,
) -> Option<Output> {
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
        programs,
        folder,
    };
    let is_empty =
        found.parts.is_empty() && found.leftovers.is_empty() && found.programs.is_empty();
    (!is_empty).then_some(found)
}

/// Folders of "target" that hold profiles: itself, one for each other platform, and each target folder of
/// its own in it ("CARGO_TARGET_DIR=target/check"; Cargo tags those as well) with its platforms.
fn layouts(target: &Path) -> Vec<PathBuf> {
    let below = |folder: &Path| -> Vec<PathBuf> {
        folders(folder)
            .into_iter()
            .filter(|name| !name.starts_with('.'))
            .map(|name| (name.contains('-'), folder.join(name)))
            .filter(|(is_platform, path)| {
                !is_real_file(&path.join(CARGO_LOCKS[0])) && (*is_platform || is_tagged(path))
            })
            .map(|(_, path)| path)
            .collect()
    };
    let mut all = vec![target.to_path_buf()];
    for inner in below(target) {
        let platforms = if is_tagged(&inner) {
            below(&inner)
        } else {
            Vec::new()
        };
        all.push(inner);
        all.extend(platforms);
    }
    all
}

fn cargo(root: &str, target: &Path, project: &Project) -> Vec<Output> {
    if !is_tagged(target) {
        return Vec::new();
    }
    let made = project.made();
    // A program linked with a library of its own project loads it from "deps".
    let release_parts: Vec<&str> = RELEASE_PARTS
        .into_iter()
        .filter(|part| *part != "deps" || !made.has_loaded_library)
        .collect();
    let profiles = layouts(target).into_iter().flat_map(|layout| {
        folders(&layout)
            .into_iter()
            .map(move |name| (name == "debug", layout.join(name)))
    });
    profiles
        .filter(|(_, profile)| is_real_file(&profile.join(CARGO_LOCKS[0])))
        .filter_map(|(is_debug, profile)| {
            if !is_debug {
                return output(
                    Tool::CargoRelease,
                    root,
                    profile,
                    &release_parts,
                    Vec::new(),
                );
            }
            let programs = made
                .programs
                .iter()
                .filter(|name| is_real_file(&profile.join(name)))
                .cloned()
                .collect();
            output(Tool::Cargo, root, profile, &CARGO_PARTS, programs)
        })
        .collect()
}

fn swift(root: &str, build: &Path, _: &Project) -> Vec<Output> {
    if !is_real_file(&build.join("workspace-state.json")) {
        return Vec::new();
    }
    let mut found: Vec<Output> = folders(build)
        .into_iter()
        .filter(|name| name.contains('-') && !name.starts_with('.'))
        .filter_map(|triple| {
            let folder = build.join(triple);
            output(Tool::SwiftPm, root, folder, &["debug"], Vec::new())
        })
        .collect();
    // Swift 6 keeps all of it in one folder, which goes only when it holds nothing but debug builds.
    let out = build.join(SWIFT_OUT);
    let products = folders(&out.join("Products"));
    let is_debug = !products.is_empty() && products.iter().all(|name| name.starts_with("Debug"));
    let is_made = is_real_dir(&out) && is_real_dir(&out.join("Intermediates.noindex"));
    let has_leftovers = folders(build)
        .iter()
        .any(|name| name.starts_with(ASIDE_PREFIX));
    if (is_made && is_debug) || has_leftovers {
        let parts: &[&str] = if is_made && is_debug {
            &[SWIFT_OUT]
        } else {
            &[]
        };
        found.extend(output(
            Tool::SwiftPm,
            root,
            build.to_path_buf(),
            parts,
            Vec::new(),
        ));
    }
    found
}

/// Whether "path", a database inside a part, is the tool's own: SwiftPM's build system keeps one of its
/// work, and its index of the source is one.
pub fn is_own_database(tool: Tool, part: &Path, path: &Path) -> bool {
    let Ok(inside) = path.strip_prefix(part) else {
        return false;
    };
    let own = |start: &str| inside.starts_with(start);
    tool == Tool::SwiftPm && (own(SWIFT_BUILD_DATA) || own("index/db") || own("Index.noindex"))
}

/// Reads the outputs of one tool from its top folder (its name in the worktree, its path).
type Look = fn(&str, &Path, &Project) -> Vec<Output>;

/// The outputs beside "manifests" (tracked files, relative to "worktree", from git). "worktree" must
/// be its real path.
pub fn find(worktree: &Path, manifests: &[String]) -> Vec<Output> {
    let mut found = Vec::new();
    // Git names a manifest with a merge conflict three times.
    let manifests: std::collections::BTreeSet<&String> = manifests.iter().collect();
    for manifest in &manifests {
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
        let project = Project {
            folder: worktree.join(folder),
            manifests: manifests.iter().map(|name| worktree.join(name)).collect(),
        };
        found.extend(look(root, &path, &project));
        if found.len() >= MAX_OUTPUTS {
            found.truncate(MAX_OUTPUTS);
            break;
        }
    }
    found
}

/// The newest change in the top levels of an output: its lock files, its programs, each part and what lies
/// directly in a part. A build writes there. Not the folder that holds the parts: this cleanup itself renames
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
    for program in &output.programs {
        newest = newest.max(changed(&output.folder.join(program))?);
    }
    for part in &output.parts {
        let part = output.folder.join(part);
        if output.tool == Tool::SwiftPm {
            // A build deep inside "out" does not show in its top levels, but always in this database.
            match fs::read_dir(part.join(SWIFT_BUILD_DATA)) {
                Ok(entries) => {
                    for entry in entries {
                        newest = newest.max(changed(&entry.ok()?.path())?);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
        newest = newest.max(changed(&part)?);
        for entry in fs::read_dir(&part).ok()? {
            // DirEntry::metadata never follows a link.
            let at = entry.and_then(|entry| entry.metadata()?.modified()).ok()?;
            newest = newest.max(at);
        }
    }
    Some(newest)
}
