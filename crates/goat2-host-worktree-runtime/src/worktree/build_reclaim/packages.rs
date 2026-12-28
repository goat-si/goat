//! What the packages of a project are built to: the file names Cargo gives their finished programs and
//! libraries, read from the manifests git tracks.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use super::producers::is_real_file;

/// A manifest longer than this is not read.
const MAX_MANIFEST: u64 = 1024 * 1024;

/// The packages that may build into the "target" beside one manifest.
pub(super) struct Project {
    /// Where that manifest is.
    pub folder: PathBuf,
    /// Every tracked manifest of the worktree.
    pub manifests: Vec<PathBuf>,
}

/// What they are built to.
#[derive(Debug, Default)]
pub(super) struct Made {
    /// A file of one of these names in a debug profile is Cargo's: the next build of that package
    /// writes over it, whoever made it.
    pub programs: BTreeSet<String>,
    /// One is a library that the project's programs load when they start.
    pub has_loaded_library: bool,
}

fn read(manifest: &Path) -> Option<Table> {
    let meta = fs::symlink_metadata(manifest).ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST {
        return None;
    }
    fs::read_to_string(manifest).ok()?.parse().ok()
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

/// A name that is one plain file name.
fn is_plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\'])
}

impl Project {
    /// Packages in a folder of their own workspace, or left out of this one, build elsewhere; without a
    /// workspace only the package itself builds here.
    pub fn made(&self) -> Made {
        let mut made = Made::default();
        let Some(root) = read(&self.folder.join("Cargo.toml")) else {
            return made;
        };
        add(&self.folder, &root, &mut made);
        let Some(workspace) = root.get("workspace") else {
            return made;
        };
        let mut elsewhere: Vec<PathBuf> = workspace
            .get("exclude")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|path| Some(self.folder.join(path.as_str()?)))
            .collect();
        let mut members = Vec::new();
        for manifest in &self.manifests {
            let Some(folder) = manifest.parent() else {
                continue;
            };
            let is_below = folder != self.folder && folder.starts_with(&self.folder);
            if !is_below || !manifest.ends_with("Cargo.toml") {
                continue;
            }
            if let Some(table) = read(manifest) {
                if table.contains_key("workspace") {
                    elsewhere.push(folder.to_path_buf());
                }
                members.push((folder, table));
            }
        }
        for (folder, table) in members {
            if !elsewhere.iter().any(|other| folder.starts_with(other)) {
                add(folder, &table, &mut made);
            }
        }
        made
    }
}

/// Adds what the package in "folder" is built to.
fn add(folder: &Path, manifest: &Table, made: &mut Made) {
    let Some(package) = manifest.get("package") else {
        return;
    };
    let Some(name) = text(package, "name") else {
        return;
    };
    let listed = manifest.get("bin").and_then(Value::as_array);
    let listed: Vec<&Value> = listed.into_iter().flatten().collect();
    let mut programs: Vec<String> = listed
        .iter()
        .filter_map(|bin| text(bin, "name").map(str::to_owned))
        .collect();
    // Programs Cargo finds by itself, unless the manifest gives their file another name.
    if package.get("autobins").and_then(Value::as_bool) != Some(false) {
        let mut add_found = |path: PathBuf, name: Option<&str>| {
            let is_listed = listed
                .iter()
                .any(|bin| text(bin, "path").is_some_and(|listed| folder.join(listed) == path));
            if let Some(name) = name
                && !is_listed
                && is_real_file(&path)
            {
                programs.push(name.to_owned());
            }
        };
        add_found(folder.join("src/main.rs"), Some(name));
        let found = fs::read_dir(folder.join("src/bin"));
        for path in found
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
        {
            let stem = path.file_stem().and_then(|stem| stem.to_str());
            if path.extension().is_some_and(|ext| ext == "rs") {
                add_found(path.clone(), stem);
            } else {
                add_found(
                    path.join("main.rs"),
                    path.file_name().and_then(|name| name.to_str()),
                );
            }
        }
    }
    made.programs
        .extend(programs.into_iter().filter(|name| is_plain(name)));
    add_library(folder, manifest, name, made);
}

fn add_library(folder: &Path, manifest: &Table, package: &str, made: &mut Made) {
    let library = manifest.get("lib");
    if library.is_none() && !is_real_file(&folder.join("src/lib.rs")) {
        return;
    }
    let name = library
        .and_then(|library| text(library, "name"))
        .map_or_else(|| package.replace('-', "_"), str::to_owned);
    if !is_plain(&name) {
        return;
    }
    let get = |key: &str| library.and_then(|library| library.get(key));
    let kinds: Vec<&str> = match get("crate-type").or_else(|| get("crate_type")) {
        Some(kinds) => kinds
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect(),
        None if get("proc-macro").and_then(Value::as_bool) == Some(true) => vec!["proc-macro"],
        None => vec!["lib"],
    };
    for kind in kinds {
        let endings: &[&str] = match kind {
            "lib" | "rlib" => &["rlib"],
            "staticlib" => &["a"],
            "cdylib" | "dylib" | "proc-macro" => &["dylib", "so"],
            _ => &[],
        };
        made.has_loaded_library |= kind == "dylib";
        made.programs
            .extend(endings.iter().map(|ending| format!("lib{name}.{ending}")));
    }
}
