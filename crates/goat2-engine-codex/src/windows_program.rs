//! Resolve bare Windows programs in PATH and PATHEXT order (shell.ts:378-423, 778-850). Search only
//! absolute directories so child cwd and std's implicit host folders cannot change the selected
//! binary. Never execute scripts or invoke a shell. A verified npm shim can identify a native
//! executable. Only the default instance may fall back to the desktop package. Preserve explicit
//! overrides.

use goat2_engine_api::windows_shim::{
    join_windows_path, names_absolute_path, path_extensions, read_head,
};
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

pub fn classify(program: &str) -> ProgramKind {
    if names_absolute_path(program) {
        ProgramKind::Absolute
    } else if program.contains(':') {
        ProgramKind::NotFullPath
    } else if program.contains(is_separator) {
        ProgramKind::Relative
    } else {
        ProgramKind::Bare
    }
}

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
    let hit = bare_hits(name, path, pathext)
        .find(|p| is_file(p))
        .ok_or_else(|| WindowsLookupError::NotFound {
            name: name.to_owned(),
        })?;
    if native(&hit) {
        Ok(hit)
    } else {
        Err(WindowsLookupError::Script { path: hit })
    }
}

fn native(path: &Path) -> bool {
    matches!(
        extension(&path.to_string_lossy()).as_deref(),
        Some(".EXE" | ".COM")
    )
}

fn bare_hits(
    name: &str,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> impl Iterator<Item = PathBuf> + use<> {
    let extensions = path_extensions(pathext.map(OsStr::to_string_lossy).as_deref());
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
    path.map(|path| goat2_engine_api::path_env::split_windows(&path.to_string_lossy()))
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| names_absolute_path(entry.trim()))
        .flat_map(move |entry| {
            candidates
                .clone()
                .into_iter()
                .map(move |candidate| PathBuf::from(join_windows_path(entry.trim(), &candidate)))
        })
}

/// Accept `codex.cmd` only when it names the expected package directory, adjacent package metadata
/// identifies `@openai/codex`, and its platform package contains the native binary
/// ([NPM_NATIVE_CODEX_HINT] on x64). Never run the shim.
pub fn npm_native_codex(
    shim: &Path,
    arch: &str,
    read: &dyn Fn(&Path) -> Option<String>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    npm_payloads(shim, arch, read)?
        .into_iter()
        .find(|exe| is_file(exe))
}

// Distinguish a verified npm install with a missing platform dependency from an
// arbitrary script. The former can fall through to another native install.
fn npm_payloads(
    shim: &Path,
    arch: &str,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Option<[PathBuf; 2]> {
    let text = shim.to_string_lossy();
    let (dir, file) = text.rsplit_once(is_separator)?;
    if !file.eq_ignore_ascii_case("codex.cmd") {
        return None;
    }
    let (platform, triple) = match arch {
        "x86_64" => ("codex-win32-x64", "x86_64-pc-windows-msvc"),
        "aarch64" => ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
        _ => return None,
    };
    let starts_codex = read(shim)
        .and_then(|body| npm_cmd_shim_target(&body))
        .is_some_and(|target| target == "node_modules/@openai/codex/bin/codex.js");
    if !starts_codex {
        return None;
    }
    let package = join_windows_path(dir, r"node_modules\@openai\codex");
    let manifest: serde_json::Value = serde_json::from_str(&read(Path::new(&join_windows_path(
        &package,
        "package.json",
    )))?)
    .ok()?;
    if manifest.get("name").and_then(serde_json::Value::as_str) != Some("@openai/codex") {
        return None;
    }
    // codex.js finds its platform package the way Node resolves it: nested in the package
    // first, then hoisted beside it (require.resolve("@openai/codex-win32-x64/package.json")).
    let binary = format!(r"node_modules\@openai\{platform}\vendor\{triple}\bin\codex.exe");
    Some(
        [
            join_windows_path(&package, &binary),
            join_windows_path(dir, &binary),
        ]
        .map(PathBuf::from),
    )
}

fn fallback_candidates_windows(
    name: &str,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
    arch: &str,
    is_file: &dyn Fn(&Path) -> bool,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Vec<PathBuf> {
    let mut result: Vec<PathBuf> = Vec::new();
    let mut first = true;
    for hit in bare_hits(name, path, pathext).filter(|p| is_file(p)) {
        let candidate = if native(&hit) {
            Some(hit)
        } else if let Some(files) = npm_payloads(&hit, arch, read) {
            files.into_iter().find(|file| is_file(file))
        } else if first {
            // Preserve the explicit refusal from resolve_with.
            break;
        } else {
            None
        };
        first = false;
        if let Some(path) = candidate
            && !result.iter().any(|p| {
                p.to_string_lossy()
                    .eq_ignore_ascii_case(&path.to_string_lossy())
            })
        {
            result.push(path);
        }
    }
    result
}

pub(crate) fn fallback_candidates_on_host(program: &Path, path: Option<&OsStr>) -> Vec<PathBuf> {
    let pathext = std::env::var_os("PATHEXT");
    fallback_candidates_windows(
        &program.to_string_lossy(),
        path,
        pathext.as_deref(),
        std::env::consts::ARCH,
        &|p| p.is_file(),
        &read_head,
    )
}

/// Accept only npm's final cmd-shim invocation and normalize its relative target to lowercase with
/// forward slashes. A package mention elsewhere proves nothing.
fn npm_cmd_shim_target(body: &str) -> Option<String> {
    let line = body.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("rem") || lower.starts_with("@rem") || lower.starts_with("::") {
        return None;
    }
    let quoted = lower.strip_suffix("%*")?.trim_end().strip_suffix('"')?;
    let target = &quoted[quoted.rfind('"')? + 1..];
    let rest = target
        .strip_prefix("%dp0%\\")
        .or_else(|| target.strip_prefix("%~dp0\\"))?;
    if rest.is_empty() || rest.contains("..") || rest.contains('%') || rest.contains(':') {
        return None;
    }
    Some(rest.replace('\\', "/"))
}

/// The program std is handed on Windows (process::resolve_program): an absolute path as given;
/// a folder-relative one joined to the child's working folder (as on Unix); a bare name looked up
/// by [resolve_bare_windows] with the child's PATH and PATHEXT; anything else refused.
pub(crate) fn resolve_with(
    program: &Path,
    child_path: Option<&OsStr>,
    pathext: Option<&OsStr>,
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
            let is_file = |candidate: &Path| candidate.is_file();
            match resolve_bare_windows(&text, child_path, pathext, &is_file) {
                Err(WindowsLookupError::Script { path }) => {
                    npm_native_codex(&path, std::env::consts::ARCH, &read_head, &is_file)
                        .ok_or_else(|| WindowsLookupError::Script { path }.into())
                }
                other => Ok(other?),
            }
        }
    }
}

/// Resolve the default provider's native CLI without applying any instance environment or auth.
#[cfg(windows)]
pub fn default_cli_path() -> io::Result<PathBuf> {
    let options = crate::engine::instance_options(&crate::CodexEngineOptions::default(), None);
    crate::process::resolve_program(&options.program, std::env::var_os("PATH").as_deref(), None)
}

/// Without an override, prefer a usable PATH binary. If neither PATH nor std's Windows search finds
/// one, try [standalone_install] then the current user's registered Codex desktop package. Never
/// execute a refused wrapper.
#[cfg(windows)]
pub(crate) fn use_installed_fallback(
    options: &mut crate::engine::CodexEngineOptions,
    std_folders: &[String],
    standalone: impl FnOnce() -> Option<PathBuf>,
    package_root: impl FnOnce() -> Option<PathBuf>,
) {
    if options.program != Path::new("codex")
        || crate::probe::resolve_binary(&options.program, options).is_some()
    {
        return;
    }
    // A native codex.exe anywhere std looks keeps PATH's answer (the refusal of an earlier
    // script, with its way out), never an install from elsewhere.
    let path = options
        .env_set
        .iter()
        .rev()
        .find(|(name, _)| crate::process::path_key(name))
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var_os("PATH"));
    if goat2_engine_api::windows_installs::std_native(
        "codex",
        path.as_deref().and_then(std::ffi::OsStr::to_str),
        std_folders,
        &|candidate| candidate.is_file(),
    )
    .is_some()
    {
        return;
    }
    if let Some(cli) = standalone().filter(|p| p.is_absolute() && p.is_file()) {
        options.program = cli;
        return;
    }
    if let Some(root) = package_root().filter(|p| p.is_absolute()) {
        let cli = root.join("app").join("resources").join("codex.exe");
        if cli.is_file() {
            options.program = cli;
        }
    }
}

/// `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`, where `irm
/// https://chatgpt.com/codex/install.ps1 | iex` puts the CLI (goat2_engine_api::windows_installs).
#[cfg(windows)]
pub(crate) fn standalone_install() -> Option<PathBuf> {
    goat2_engine_api::windows_installs::installed_cli(
        "codex",
        &|name| std::env::var(name).ok(),
        &|cli| cli.is_file(),
    )
}

/// Resolve the Store application's identity, so updates or a different installation volume do
/// not leave a stale versioned WindowsApps path. This does not launch the desktop app.
#[cfg(windows)]
pub(crate) fn registered_desktop_root() -> Option<PathBuf> {
    use windows::{ApplicationModel::AppInfo, core::HSTRING};
    let id = HSTRING::from("OpenAI.Codex_2p2nqsd0c76g0!App");
    let root = AppInfo::GetFromAppUserModelId(&id)
        .ok()?
        .Package()
        .ok()?
        .InstalledPath()
        .ok()?;
    Some(PathBuf::from(root.to_os_string()))
}

#[cfg(test)]
#[path = "windows_program_tests.rs"]
mod tests;
