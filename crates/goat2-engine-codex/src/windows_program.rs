//! Finding the program to start on Windows, where std appends only `.exe` to a bare name and
//! would also look in the host's own folders.
//!
//! A bare name is searched on PATH with each PATHEXT extension, in PATH order, as v1
//! `packages/shared/src/shell.ts:378-423` (PATHEXT candidates) and `:778-850` (`resolveSpawnCommand`,
//! used for Codex by `apps/server/src/provider/CodexProvider.ts:423` and
//! `orchestration-v2/Adapters/CodexAppServerClientFactory.ts:86`) do at 905c3e48af9. Only absolute PATH
//! entries are searched and a miss is an error, so the file checked is the file started whatever
//! the child's working folder (std's own search would add the host's exe folder and system folders).
//!
//! GOAT 2 starts only native binaries and never a shell: v1 runs a `.cmd` hit through an escaped
//! cmd.exe (`shell.ts:831-848`); here a script hit is refused, naming the provider's binary path as
//! the way out. That includes npm's `codex.cmd` (`npm i -g @openai/codex` leaves only shims on PATH):
//! the error names where the npm package keeps the native `codex.exe`.
//!
//! Paths are Windows strings joined with `\`, independent of the host, so the tests run anywhere.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

/// Where `npm i -g @openai/codex` (0.174.0, x64) keeps the native binary its `codex.cmd` starts.
pub const NPM_NATIVE_CODEX_HINT: &str = r"%APPDATA%\npm\node_modules\@openai\codex\node_modules\@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe";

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
    /// The first hit is a script (`.cmd`, `.bat`, `.ps1`, ...), which GOAT does not start.
    Script {
        path: PathBuf,
    },
    NotFullPath {
        program: String,
    },
}

const WAY_OUT: &str = "set the provider's binary path to the full path of a native codex.exe";

impl std::fmt::Display for WindowsLookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound { name } => write!(f, "{name} not found on PATH; {WAY_OUT}"),
            Self::Script { path } => write!(
                f,
                "{} is a script and GOAT starts no shell; {WAY_OUT} (an npm install keeps it at {NPM_NATIVE_CODEX_HINT})",
                path.display()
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

/// The file to start for a bare `name`: the first absolute PATH entry holding `name` with a PATHEXT
/// extension (or as named, when its own extension is one), extensions in PATHEXT order. A `.exe` or
/// `.com` hit is started; any other hit is refused, as is a miss.
pub fn resolve_bare_windows(
    name: &str,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
    is_file: &dyn Fn(&Path) -> bool,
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
            if !is_file(&hit) {
                continue;
            }
            return match extension(candidate).as_deref() {
                Some(".EXE" | ".COM") => Ok(hit),
                _ => Err(WindowsLookupError::Script { path: hit }),
            };
        }
    }
    Err(not_found())
}

/// The program std is handed on Windows (process::resolve_program): an absolute path as given;
/// a folder-relative one joined to the child's working folder (as on Unix); a bare name looked up
/// by [resolve_bare_windows] with the child's PATH and this host's PATHEXT; anything else refused.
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
            Ok(resolve_bare_windows(
                &text,
                child_path,
                pathext.as_deref(),
                &|candidate: &Path| candidate.is_file(),
            )?)
        }
    }
}

#[cfg(test)]
#[path = "windows_program_tests.rs"]
mod tests;
