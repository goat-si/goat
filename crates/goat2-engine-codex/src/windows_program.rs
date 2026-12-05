//! Finding the program to start on Windows, where std appends only `.exe` to a bare name and
//! would also look in the host's own folders.
//!
//! The usual Windows install, `npm i -g @openai/codex`, puts `codex`, `codex.cmd` and `codex.ps1`
//! (npm shims that start Node, which then starts the native binary) in `%APPDATA%\npm` on PATH, with
//! no `codex.exe` there, so a bare `codex` was never found (live on Windows 11, 2026-12-05:
//! "program not found"). A bare name is searched on PATH with each PATHEXT extension, in PATH order,
//! as v1 `packages/shared/src/shell.ts:378-423` (PATHEXT candidates) and `:778-850`
//! (`resolveSpawnCommand`, used for Codex by `apps/server/src/provider/CodexProvider.ts:423` and
//! `orchestration-v2/Adapters/CodexAppServerClientFactory.ts:86`) do at 905c3e48af9.
//!
//! GOAT 2 starts only native binaries and never a shell: v1 runs a `.cmd` hit through an escaped
//! cmd.exe (`shell.ts:831-848`); here Codex's own npm shim maps to the package's native `codex.exe`
//! (the places `bin/codex.js` of `@openai/codex` 0.174.0 looks in, plus older packages' layout) and any
//! other script is refused, naming the provider's binary path as the way out. Only absolute PATH
//! entries are searched, and a miss is an error, so the file checked is the file started whatever
//! the child's working folder (std's own search would add the host's exe folder and system folders).
//!
//! Paths are Windows strings joined with `\`, independent of the host, so the tests run anywhere.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

/// The file system the lookup may ask.
pub struct WindowsFs<'a> {
    pub is_file: &'a dyn Fn(&Path) -> bool,
    /// The final path with links and junctions resolved; None when it does not exist.
    pub canonicalize: &'a dyn Fn(&Path) -> Option<PathBuf>,
}

/// How Windows reads a program setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramKind {
    /// No folder: searched on PATH.
    Bare,
    /// `C:\...`, `C:/...` or a `\\server\share` path: started as given.
    Absolute,
    /// Relative to the child's working folder: a folder in it (`bin\codex.exe`), or rooted on its
    /// drive (`\tools\codex.exe`), which is how Windows reads it for that folder.
    Relative,
    /// Drive-relative (`C:codex`): depends on a per-drive current folder the child does not share,
    /// so it is refused.
    NotFullPath,
}

fn is_separator(c: char) -> bool {
    c == '\\' || c == '/'
}

fn is_absolute(text: &str) -> bool {
    let mut chars = text.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(a), Some(b), _) if is_separator(a) && is_separator(b) => true,
        (Some(drive), Some(':'), Some(sep)) => drive.is_ascii_alphabetic() && is_separator(sep),
        _ => false,
    }
}

pub fn classify(program: &str) -> ProgramKind {
    if is_absolute(program) {
        ProgramKind::Absolute
    } else if program.contains(':') {
        ProgramKind::NotFullPath
    } else if program.contains(is_separator) {
        ProgramKind::Relative
    } else {
        ProgramKind::Bare
    }
}

/// Why a program cannot be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsLookupError {
    /// No absolute PATH entry holds the name with a PATHEXT extension.
    NotFound {
        name: String,
    },
    /// The first hit is a script other than Codex's npm shim.
    Script {
        path: PathBuf,
    },
    /// Codex's npm shim, but its package holds no native binary inside the npm folder.
    ShimWithoutNative {
        shim: PathBuf,
    },
    NotFullPath {
        program: String,
    },
}

impl std::fmt::Display for WindowsLookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const WAY_OUT: &str = "set the provider's binary path to the full path of a native .exe";
        match self {
            Self::NotFound { name } => write!(f, "{name} not found on PATH; {WAY_OUT}"),
            Self::Script { path } => write!(
                f,
                "{} is a script and GOAT starts no shell; {WAY_OUT}",
                path.display()
            ),
            Self::ShimWithoutNative { shim } => write!(
                f,
                "{} is the Codex npm shim but its package has no native codex.exe; reinstall @openai/codex or {WAY_OUT}",
                shim.display()
            ),
            Self::NotFullPath { program } => {
                write!(f, "{program} is not a full path; {WAY_OUT}")
            }
        }
    }
}

impl From<WindowsLookupError> for io::Error {
    fn from(error: WindowsLookupError) -> Self {
        let kind = match error {
            WindowsLookupError::NotFound { .. } => io::ErrorKind::NotFound,
            _ => io::ErrorKind::InvalidInput,
        };
        io::Error::new(kind, error.to_string())
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with(is_separator) {
        format!("{dir}{name}")
    } else {
        format!("{dir}\\{name}")
    }
}

/// v1 `shell.ts:378-394`, keeping only well-formed entries (a dot and 1-8 letters or digits, so no
/// entry can leave the PATH folder): upper-cased, duplicates dropped; none left is the default.
fn path_extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let raw = pathext.map(OsStr::to_string_lossy).unwrap_or_default();
    let mut parsed: Vec<String> = Vec::new();
    for entry in raw.split(';') {
        let entry = entry.trim();
        let well_formed = entry.strip_prefix('.').is_some_and(|rest| {
            (1..=8).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        let ext = entry.to_uppercase();
        if well_formed && !parsed.contains(&ext) {
            parsed.push(ext);
        }
    }
    if parsed.is_empty() {
        [".COM", ".EXE", ".BAT", ".CMD"].map(String::from).to_vec()
    } else {
        parsed
    }
}

/// The upper-cased extension of a file name (`.CMD`); a leading dot alone is none.
fn extension(name: &str) -> Option<String> {
    match name.rfind('.') {
        Some(0) | None => None,
        Some(i) => Some(name[i..].to_uppercase()),
    }
}

/// Codex's npm platform package and Rust target triple for a `std::env::consts::ARCH`.
fn codex_target(arch: &str) -> Option<(&'static str, &'static str)> {
    match arch {
        "x86_64" => Some(("codex-win32-x64", "x86_64-pc-windows-msvc")),
        "aarch64" => Some(("codex-win32-arm64", "aarch64-pc-windows-msvc")),
        _ => None,
    }
}

/// Case-insensitive, separator-agnostic: whether `path` lies inside `folder`.
fn is_inside(path: &Path, folder: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    let folder = norm(folder);
    let folder = folder.trim_end_matches('\\');
    norm(path)
        .strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('\\') && rest.len() > 1)
}

/// The native `codex.exe` for the npm shim `dir\codex.cmd`: only when `dir\node_modules\@openai\codex` is
/// a package, and only a binary whose final path stays inside the final path of
/// `dir\node_modules\@openai`, which in turn stays inside the final path of `dir` (so a junction at
/// `node_modules` or `@openai` cannot move the anchor). Any final path that cannot be read fails closed.
/// The binary's final path is returned as read (verbatim `\\?\` and all): the file checked is the
/// file started.
fn npm_native_codex(
    dir: &str,
    shim: &Path,
    arch: &str,
    fs: &WindowsFs<'_>,
) -> Result<PathBuf, WindowsLookupError> {
    let scope = join(dir, r"node_modules\@openai");
    let package = join(&scope, "codex");
    if !(fs.is_file)(Path::new(&join(&package, "package.json"))) {
        return Err(WindowsLookupError::Script {
            path: shim.to_path_buf(),
        });
    }
    let no_native = || WindowsLookupError::ShimWithoutNative {
        shim: shim.to_path_buf(),
    };
    let (platform_package, triple) = codex_target(arch).ok_or_else(no_native)?;
    let root_final = (fs.canonicalize)(Path::new(dir)).ok_or_else(no_native)?;
    let scope_final = (fs.canonicalize)(Path::new(&scope))
        .filter(|scope| is_inside(scope, &root_final))
        .ok_or_else(no_native)?;
    let vendors = [
        // npm nests the optional platform package (0.174.0) or hoists it beside the package.
        join(
            &package,
            &format!(r"node_modules\@openai\{platform_package}\vendor"),
        ),
        join(&scope, &format!(r"{platform_package}\vendor")),
        join(&package, "vendor"),
    ];
    let native = vendors
        .iter()
        .flat_map(|vendor| {
            [
                join(vendor, &format!(r"{triple}\bin\codex.exe")),
                // Older packages.
                join(vendor, &format!(r"{triple}\codex\codex.exe")),
            ]
        })
        .map(PathBuf::from)
        .find(|candidate| (fs.is_file)(candidate))
        .ok_or_else(no_native)?;
    (fs.canonicalize)(&native)
        .filter(|real| is_inside(real, &scope_final))
        .ok_or_else(no_native)
}

/// The file to start for a bare `name`: the first absolute PATH entry holding `name` with a PATHEXT
/// extension (or as named, when its own extension is one), extensions in PATHEXT order. A `.exe` or
/// `.com` hit is started; `codex.cmd` of Codex's npm package is its native binary; any other hit is
/// refused, as is a miss.
pub fn resolve_bare_windows(
    name: &str,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
    arch: &str,
    fs: &WindowsFs<'_>,
) -> Result<PathBuf, WindowsLookupError> {
    let not_found = || WindowsLookupError::NotFound {
        name: name.to_owned(),
    };
    let extensions = path_extensions(pathext);
    // v1 shell.ts:396-423: each extension upper- and lower-cased (a case-sensitive folder).
    let candidates: Vec<String> = match extension(name) {
        Some(ext) if extensions.contains(&ext) => vec![name.to_owned()],
        _ => extensions
            .iter()
            .flat_map(|ext| {
                [
                    format!("{name}{ext}"),
                    format!("{name}{}", ext.to_lowercase()),
                ]
            })
            .collect(),
    };
    let path = path.ok_or_else(not_found)?.to_string_lossy().into_owned();
    for entry in path.split(';') {
        let entry = entry.trim().trim_matches('"');
        if !is_absolute(entry) {
            continue;
        }
        for candidate in &candidates {
            let hit = PathBuf::from(join(entry, candidate));
            if !(fs.is_file)(&hit) {
                continue;
            }
            return match extension(candidate).as_deref() {
                Some(".EXE" | ".COM") => Ok(hit),
                Some(".CMD") if name == "codex" => npm_native_codex(entry, &hit, arch, fs),
                _ => Err(WindowsLookupError::Script { path: hit }),
            };
        }
    }
    Err(not_found())
}

/// The program std is handed on Windows (process::resolve_program): an absolute path as given;
/// a folder-relative one joined to the child's working folder (as on Unix); a bare name looked up
/// by [resolve_bare_windows] with the child's PATH and this host's PATHEXT and arch; anything else
/// refused.
pub fn resolve_on_host(
    program: &Path,
    child_path: Option<&OsStr>,
    cwd: Option<&Path>,
) -> io::Result<PathBuf> {
    let text = program.to_string_lossy();
    if text.is_empty() {
        return Ok(program.to_path_buf());
    }
    match classify(&text) {
        ProgramKind::Absolute => Ok(program.to_path_buf()),
        ProgramKind::NotFullPath => Err(WindowsLookupError::NotFullPath {
            program: text.into_owned(),
        }
        .into()),
        ProgramKind::Relative => {
            let base = match cwd {
                Some(dir) if dir.is_absolute() => dir.to_path_buf(),
                Some(dir) => std::env::current_dir()?.join(dir),
                None => std::env::current_dir()?,
            };
            Ok(base.join(program))
        }
        ProgramKind::Bare => {
            let pathext = std::env::var_os("PATHEXT");
            let is_file = |candidate: &Path| candidate.is_file();
            // Final paths stay verbatim (`\\?\C:\...`, `\\?\UNC\...`): stripping the prefix lets Win32
            // normalisation (trailing dots and spaces, MAX_PATH) name another file than the checked one.
            let canonicalize = |candidate: &Path| std::fs::canonicalize(candidate).ok();
            Ok(resolve_bare_windows(
                &text,
                child_path,
                pathext.as_deref(),
                std::env::consts::ARCH,
                &WindowsFs {
                    is_file: &is_file,
                    canonicalize: &canonicalize,
                },
            )?)
        }
    }
}

#[cfg(test)]
#[path = "windows_program_tests.rs"]
mod tests;
