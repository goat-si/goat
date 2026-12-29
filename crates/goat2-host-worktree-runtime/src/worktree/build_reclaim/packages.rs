//! What the packages of a project are built to: the file names Cargo gives their finished programs and
//! libraries, read from the manifests git tracks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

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
    /// A finished release may need its "deps": it can load a library from there, or its debug info is
    /// there. Also when a manifest cannot be read.
    pub keeps_release_deps: bool,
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

/// Whether "name" is like "pattern", where "*" stands for anything. Other signs of a pattern are not known
/// here, so such a member is not found and its programs stay.
fn is_like(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, rest)) => name.strip_prefix(start).is_some_and(|left| {
            let mut ends = left.char_indices().map(|(at, _)| at).chain([left.len()]);
            ends.any(|at| is_like(rest, &left[at..]))
        }),
    }
}

/// Whether "folder", relative to the workspace, is one "pattern" of its members names.
fn is_member(pattern: &str, folder: &Path) -> bool {
    let steps: Vec<&str> = pattern
        .split('/')
        .filter(|step| !matches!(*step, "" | "."))
        .collect();
    let names: Vec<_> = folder.iter().filter_map(|name| name.to_str()).collect();
    steps.len() == names.len()
        && steps
            .iter()
            .zip(names)
            .all(|(step, name)| is_like(step, name))
}

/// "path" without "." and "..".
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for step in path.components() {
        match step {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            step => out.push(step),
        }
    }
    out
}

/// The folders "table" takes dependencies from.
fn paths_in(table: Option<&Value>, folder: &Path) -> Vec<PathBuf> {
    let listed = table.and_then(Value::as_table).into_iter().flatten();
    listed
        .filter_map(|(_, one)| Some(plain(&folder.join(text(one, "path")?))))
        .collect()
}

/// The folders a package takes dependencies from.
fn dependencies(manifest: &Table, folder: &Path) -> Vec<PathBuf> {
    let platforms = manifest.get("target").and_then(Value::as_table);
    let platforms = platforms
        .into_iter()
        .flatten()
        .filter_map(|(_, one)| one.as_table());
    std::iter::once(manifest)
        .chain(platforms)
        .flat_map(|table| {
            ["dependencies", "dev-dependencies", "build-dependencies"]
                .map(|kind| paths_in(table.get(kind), folder))
        })
        .flatten()
        .collect()
}

/// Whether a profile asks for debug info of single packages. Then it can be inside the libraries in "deps"
/// while the project's own object files have none.
fn has_debug_for_some(root: &Table) -> bool {
    let profiles = root.get("profile").and_then(Value::as_table);
    profiles
        .into_iter()
        .flatten()
        .filter(|(name, _)| !matches!(name.as_str(), "dev" | "test"))
        .filter_map(|(_, profile)| profile.get("package")?.as_table())
        .flatten()
        .any(|(_, package)| package.get("debug").is_some())
}

/// Whether the library of a package is one that programs load when they start.
fn is_loaded(manifest: &Table) -> bool {
    let library = manifest.get("lib");
    let kinds = library.and_then(|lib| lib.get("crate-type").or_else(|| lib.get("crate_type")));
    let kinds = kinds.and_then(Value::as_array).into_iter().flatten();
    kinds.filter_map(Value::as_str).any(|kind| kind == "dylib")
}

impl Project {
    /// The members of the workspace and what they take from folders in it. Packages in a folder of their
    /// own workspace, or left out of this one, build elsewhere; without a workspace only the package itself
    /// builds here.
    pub fn made(&self) -> Made {
        let mut made = Made::default();
        let mut tables = BTreeMap::new();
        for manifest in self
            .manifests
            .iter()
            .filter(|path| path.ends_with("Cargo.toml"))
        {
            match (manifest.parent(), read(manifest)) {
                (Some(folder), Some(table)) => {
                    made.keeps_release_deps |= is_loaded(&table);
                    tables.insert(folder.to_path_buf(), table);
                }
                // It may say anything.
                _ => made.keeps_release_deps = true,
            }
        }
        let Some(root) = tables.get(&self.folder) else {
            made.keeps_release_deps = true;
            return made;
        };
        made.keeps_release_deps |= has_debug_for_some(root);
        add(&self.folder, root, &mut made);
        let Some(workspace) = root.get("workspace") else {
            return made;
        };
        let list = |key: &str| {
            let list = workspace.get(key).and_then(Value::as_array);
            list.into_iter().flatten().filter_map(Value::as_str)
        };
        let mut elsewhere: Vec<PathBuf> =
            list("exclude").map(|path| self.folder.join(path)).collect();
        let mut wanted = dependencies(root, &self.folder);
        wanted.extend(paths_in(workspace.get("dependencies"), &self.folder));
        for (folder, table) in &tables {
            let Ok(inside) = folder.strip_prefix(&self.folder) else {
                continue;
            };
            if inside.as_os_str().is_empty() {
                continue;
            }
            if table.contains_key("workspace") {
                elsewhere.push(folder.clone());
            }
            if list("members").any(|pattern| is_member(pattern, inside)) {
                wanted.push(folder.clone());
            }
        }
        let mut seen = BTreeSet::from([self.folder.clone()]);
        while let Some(folder) = wanted.pop() {
            let is_here = folder.starts_with(&self.folder)
                && !elsewhere.iter().any(|other| folder.starts_with(other));
            if !is_here || !seen.insert(folder.clone()) {
                continue;
            }
            if let Some(table) = tables.get(&folder) {
                add(&folder, table, &mut made);
                wanted.extend(dependencies(table, &folder));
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
        made.programs
            .extend(endings.iter().map(|ending| format!("lib{name}.{ending}")));
    }
}
