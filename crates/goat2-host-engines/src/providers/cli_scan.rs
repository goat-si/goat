//! The provider CLIs on this machine as `goat2 doctor` sees them: every copy on PATH and in the folders CLIs are
//! usually in, whether it answers with its version, and what npm needs to install one. It reads and asks for
//! versions, and installs, signs in and changes nothing.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::binary_identity::{self, Answer};
use super::install_recipes::{self, Recipe};

pub use goat2_engine_acp::probe::support::redact_home;

/// How long one copy may take to say its version: node starting on a busy machine.
const VERSION_WITHIN: Duration = Duration::from_secs(10);

/// One copy of a provider's CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub path: PathBuf,
    pub on_path: bool,
    /// None when it did not start or say its version.
    pub version: Option<String>,
}

/// One provider's CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
    pub driver: &'static str,
    pub display_name: &'static str,
    /// Its npm package, when npm installs it on this OS.
    pub npm_package: Option<&'static str>,
    /// PATH order first, then the other folders'.
    pub copies: Vec<Copy>,
}

/// Every built-in provider's CLI, with the copies found through `path` and under `home`. The versions are asked for
/// at once, each for at most ten seconds.
pub fn scan(path: Option<&OsStr>, home: Option<&Path>) -> Vec<Cli> {
    scan_in(&install_recipes::search_dirs(path, home), path)
}

fn scan_in(dirs: &[PathBuf], path: Option<&OsStr>) -> Vec<Cli> {
    std::thread::scope(|scope| {
        let running: Vec<_> = install_recipes::all()
            .map(|recipe| (recipe, scope.spawn(move || copies(recipe, dirs, path))))
            .collect();
        running
            .into_iter()
            .map(|(recipe, copies)| Cli {
                driver: recipe.driver,
                display_name: recipe.display_name,
                npm_package: install_recipes::npm_package(recipe),
                copies: copies.join().unwrap_or_default(),
            })
            .collect()
    })
}

fn copies(recipe: &Recipe, dirs: &[PathBuf], path: Option<&OsStr>) -> Vec<Copy> {
    let mut seen = std::collections::HashSet::new();
    install_recipes::installed_files(recipe, dirs)
        .filter(|file| seen.insert(std::fs::canonicalize(file).unwrap_or_else(|_| file.clone())))
        .filter_map(|file| {
            let version = match binary_identity::answer_of(recipe.driver, &file, VERSION_WITHIN) {
                Answer::Version(version) => Some(version),
                Answer::Silent => None,
                // It is listed under the provider it belongs to.
                Answer::Other => return None,
            };
            let folder = file.parent().unwrap_or(Path::new(""));
            Some(Copy {
                on_path: goat2_engine_api::cli_dirs::is_on_path(folder, path),
                version,
                path: file,
            })
        })
        .collect()
}

/// The folders an npm that never finished left in `prefix` beside the CLIs GOAT installs (install_recipes_posix.rs
/// tells what they do).
pub fn npm_leftovers(prefix: &Path) -> Vec<PathBuf> {
    let modules = prefix.join(if cfg!(windows) {
        "node_modules"
    } else {
        "lib/node_modules"
    });
    let mut found: Vec<PathBuf> = install_recipes::all()
        .filter_map(install_recipes::known_npm_package)
        .flat_map(|package| {
            let package = modules.join(package);
            let start = format!(
                ".{}-",
                package.file_name().unwrap_or_default().to_string_lossy()
            );
            let is_leftover = move |name: &str| {
                name.strip_prefix(&start).is_some_and(|rest| {
                    rest.len() == 8 && rest.bytes().all(|b| b.is_ascii_alphanumeric())
                })
            };
            let entries = package.parent().and_then(|dir| std::fs::read_dir(dir).ok());
            entries
                .into_iter()
                .flatten()
                .flatten()
                .filter(move |entry| {
                    entry.file_type().is_ok_and(|kind| kind.is_dir())
                        && entry.file_name().to_str().is_some_and(&is_leftover)
                })
                .map(|entry| entry.path())
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The folders of npm's global `prefix` this user cannot write.
#[cfg(unix)]
pub fn unwritable_npm_folders(prefix: &Path) -> Vec<PathBuf> {
    ["", "lib", "lib/node_modules", "bin"]
        .iter()
        .map(|below| prefix.join(below))
        .filter(|dir| dir.exists() && !can_write(dir))
        .collect()
}

/// The folder that keeps GOAT from making its install locks under `home`: the nearest one that is there, when this
/// user cannot write it.
#[cfg(unix)]
pub fn unwritable_lock_folder(home: &Path) -> Option<PathBuf> {
    let locks = home.join(goat2_engine_api::install_lock::LOCKS_DIR);
    let nearest = locks.ancestors().find(|dir| dir.exists())?;
    (!can_write(nearest)).then(|| nearest.to_path_buf())
}

#[cfg(unix)]
fn can_write(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(dir.as_os_str().as_bytes()).is_ok_and(|path| {
        // SAFETY: a plain syscall on a NUL-terminated path that outlives the call.
        unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::W_OK, libc::AT_EACCESS) == 0 }
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn program(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn every_copy_is_listed_with_what_it_answers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        program(
            &root.join("first/codex"),
            "echo 'env: node: gone' >&2; exit 127",
        );
        program(&root.join("second/codex"), "echo codex-cli 0.180.0");
        program(
            &root.join("home/.volta/bin/codex"),
            "echo codex-cli 0.170.1",
        );
        std::fs::create_dir(root.join("alias")).unwrap();
        std::os::unix::fs::symlink(root.join("second/codex"), root.join("alias/codex")).unwrap();
        // The version check of a version manager's shim must not install anything.
        program(
            &root.join("second/pi"),
            "[ \"$npm_config_offline$MISE_AUTO_INSTALL\" = true0 ] && echo 1.2.3",
        );
        // Grok installs an `agent` too, and that one is no Cursor that does not start.
        program(&root.join("home/.grok/bin/grok"), "echo grok 2.0.15");
        for name in ["grok", "agent"] {
            let link = root.join("alias").join(name);
            std::os::unix::fs::symlink(root.join("home/.grok/bin/grok"), link).unwrap();
        }
        let path =
            std::env::join_paths(["first", "second", "alias"].map(|d| root.join(d))).unwrap();
        // Not this machine's own folders, whose CLIs would be started.
        let mut dirs = install_recipes::search_dirs(Some(&path), Some(&root.join("home")));
        dirs.retain(|dir| dir.starts_with(root));
        let found = scan_in(&dirs, Some(&path));
        let of = |driver: &str| {
            let cli = found.iter().find(|cli| cli.driver == driver).unwrap();
            let copies = cli.copies.iter().filter(|c| c.path.starts_with(root));
            copies
                .map(|c| {
                    let path = c.path.strip_prefix(root).unwrap().display().to_string();
                    (path, c.on_path, c.version.clone())
                })
                .collect::<Vec<_>>()
        };
        let copy = |path: &str, on_path, version: Option<&str>| {
            (path.to_owned(), on_path, version.map(str::to_owned))
        };
        assert_eq!(
            of("codex"),
            [
                copy("first/codex", true, None),
                copy("second/codex", true, Some("0.180.0")),
                copy("home/.volta/bin/codex", false, Some("0.170.1")),
            ]
        );
        assert_eq!(of("pi"), [copy("second/pi", true, Some("1.2.3"))]);
        assert!(of("cursor").is_empty(), "{:?}", of("cursor"));
        assert_eq!(of("grok"), [copy("alias/grok", true, Some("2.0.15"))]);
    }

    #[test]
    fn only_folders_npm_names_that_way_are_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let modules = dir.path().join("lib/node_modules");
        for folder in [
            "@openai/codex",
            "@openai/.codex-Ab12Cd34",
            "@openai/.codex-notes",
            "@openai/.other-Ab12Cd34",
            ".omo-ai-Zz99Zz99",
        ] {
            std::fs::create_dir_all(modules.join(folder)).unwrap();
        }
        assert_eq!(
            npm_leftovers(dir.path()),
            [".omo-ai-Zz99Zz99", "@openai/.codex-Ab12Cd34"].map(|f| modules.join(f))
        );
        assert!(npm_leftovers(&dir.path().join("none")).is_empty());
    }
}
