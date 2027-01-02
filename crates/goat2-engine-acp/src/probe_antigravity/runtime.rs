//! Finding the Antigravity runtime: a custom executable, the managed release, or one on PATH
//! (v1 AntigravityInstallation.ts:154-308).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::*;
use crate::agents::antigravity::{AntigravityInstallation, parse_version};
use crate::probe::support::{
    CliError, CommandResult, cli_candidates, parse_generic_cli_version, spawn_and_collect,
    version_environment,
};

/// The runtime a probe or session uses (v1 `AntigravityExecutable` without the harness).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRuntime {
    pub executable: PathBuf,
    /// Known without starting it for a managed release (its install record), and for an `agy` that
    /// already said it ([Self::with_cli_version]).
    pub version: Option<String>,
    pub managed: bool,
}

/// How long `agy --version` may take.
const CLI_VERSION_TIMEOUT: Duration = Duration::from_secs(3);
/// After a read without an answer (a busy machine), when the program is asked again.
const CLI_VERSION_RETRY: Duration = Duration::from_secs(5 * 60);
/// The programs whose version is remembered, the newest last.
const MAX_CLI_VERSIONS: usize = 16;

static CLI_VERSIONS: Mutex<VecDeque<KnownCli>> = Mutex::new(VecDeque::new());

/// What `agy --version` said.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CliVersion {
    Known(String),
    /// It said no version (in time). It may still run otherwise, also when this ended with an error.
    Unknown,
    /// It cannot run: it did not start.
    Broken,
}

/// The file a version was read from. An update in place changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CliFile {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    /// npm gives every file it installs the same modification time.
    #[cfg(unix)]
    changed: (i64, i64),
}

impl CliFile {
    fn of(executable: &Path) -> Option<Self> {
        let path = std::fs::canonicalize(executable).ok()?;
        let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
        Some(Self {
            path,
            modified: meta.modified().ok(),
            len: meta.len(),
            #[cfg(unix)]
            changed: {
                use std::os::unix::fs::MetadataExt;
                (meta.ctime(), meta.ctime_nsec())
            },
        })
    }
}

struct KnownCli {
    file: CliFile,
    version: CliVersion,
    /// None: for as long as the file stays the same.
    until: Option<Instant>,
}

fn known_cli_version(file: &CliFile) -> Option<CliVersion> {
    CLI_VERSIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|known| known.file == *file && known.until.is_none_or(|t| Instant::now() < t))
        .map(|known| known.version.clone())
}

/// Whether `executable` is the `agy` CLI. The standalone ACP server is never started to ask for its
/// version: it unpacks about 1 GB for each launch.
fn is_cli(executable: &Path) -> bool {
    AntigravityInstallation::external(executable.to_owned())
        .harness_path
        .is_none()
}

/// The version of the `agy` CLI at `executable`, asked once for each version of its file. Blocks
/// for up to [CLI_VERSION_TIMEOUT] the first time.
fn cli_version(executable: &Path, env: &BTreeMap<String, String>) -> CliVersion {
    let Some(file) = CliFile::of(executable) else {
        return CliVersion::Broken;
    };
    if let Some(known) = known_cli_version(&file) {
        return known;
    }
    let (version, until) = match ask_version(executable, env) {
        Some(Ok(Some(output))) if output.code == 0 => (
            parse_generic_cli_version(&output.stdout)
                .map_or(CliVersion::Unknown, CliVersion::Known),
            None,
        ),
        Some(Ok(Some(_))) => (CliVersion::Unknown, None),
        // Whether it starts can change without its file (a missing interpreter): ask again.
        Some(Err(CliError::Spawn(_) | CliError::CommandNotFound)) => return CliVersion::Broken,
        _ => (
            CliVersion::Unknown,
            Some(Instant::now() + CLI_VERSION_RETRY),
        ),
    };
    let mut known = CLI_VERSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    known.retain(|known| known.file.path != file.path);
    if known.len() >= MAX_CLI_VERSIONS {
        known.pop_front();
    }
    known.push_back(KnownCli {
        file,
        version: version.clone(),
        until,
    });
    version
}

type VersionAnswer = Result<Option<CommandResult>, CliError>;

/// Run `executable --version` as the provider probes do (no credentials, bounded, killed on
/// timeout), from a caller that may or may not be on a tokio runtime. None: it could not be run.
fn ask_version(executable: &Path, env: &BTreeMap<String, String>) -> Option<VersionAnswer> {
    let env = version_environment(env, &[]);
    let cwd = safe_process_cwd();
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        let args = ["--version".to_owned()];
        Some(runtime.block_on(spawn_and_collect(
            executable,
            &args,
            &env,
            cwd.as_deref(),
            CLI_VERSION_TIMEOUT,
        )))
    };
    let ask = || std::thread::scope(|scope| scope.spawn(run).join().ok().flatten());
    // The other tasks of this worker go on elsewhere meanwhile.
    match tokio::runtime::Handle::try_current().map(|handle| handle.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(ask),
        _ => ask(),
    }
}

impl ResolvedRuntime {
    /// A runtime the person installed. Its version is known here only when it was asked before.
    fn external(executable: PathBuf) -> Self {
        let version = CliFile::of(&executable)
            .filter(|_| is_cli(&executable))
            .and_then(|file| known_cli_version(&file))
            .and_then(|version| match version {
                CliVersion::Known(version) => Some(version),
                _ => None,
            });
        Self {
            executable,
            version,
            managed: false,
        }
    }

    /// This runtime with the version of a person's own `agy`, asked and remembered when it is not
    /// known yet. Nobody asked for it to start, so one that macOS would ask about stays unknown. Blocks: call it off the runtime.
    pub fn with_cli_version(mut self, env: &BTreeMap<String, String>) -> Self {
        if self.version.is_none()
            && !self.managed
            && is_cli(&self.executable)
            && !goat2_engine_api::macos_asks::would_ask(&self.executable)
            && let CliVersion::Known(version) = cli_version(&self.executable, env)
        {
            self.version = Some(version);
        }
        self
    }

    /// Whether every `agy` that starting `program` can end up running is `release` or newer. A bare
    /// name is looked up on `env`'s PATH, and a start goes on to the next one there with the same
    /// arguments, so an older or unknown one among them counts; one that cannot run does not. Nobody
    /// asked for a later one, so one that macOS would ask about is not started and stays unknown.
    pub fn every_cli_is_at_least(
        program: &Path,
        env: &BTreeMap<String, String>,
        release: (u64, u64, u64),
    ) -> bool {
        let candidates: Vec<PathBuf> = if program.is_absolute() {
            vec![program.to_owned()]
        } else {
            cli_candidates(program, env).collect()
        };
        let mut known = false;
        for (at, candidate) in candidates.into_iter().enumerate() {
            if !is_cli(&candidate)
                || (at > 0 && goat2_engine_api::macos_asks::would_ask(&candidate))
            {
                return false;
            }
            match cli_version(&candidate, env) {
                CliVersion::Known(version)
                    if parse_version(Some(&version)).is_some_and(|v| v >= release) =>
                {
                    known = true;
                }
                CliVersion::Broken => {}
                _ => return false,
            }
        }
        known
    }
}

/// v1 `managedDirectory` (AntigravityInstallation.ts:154-159): `<baseDir>/tools/antigravity-acp/<platform>-<arch>`,
/// with Node's platform and architecture names.
pub fn managed_directory(base_dir: &Path) -> PathBuf {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    base_dir
        .join("tools")
        .join("antigravity-acp")
        .join(format!("{platform}-{arch}"))
}

fn executable_with_size(path: &Path, bytes: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|m| {
        #[cfg(unix)]
        let runnable = {
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let runnable = true;
        m.is_file() && m.len() == bytes && runnable
    })
}

/// v1 `completedRelease` (AntigravityInstallation.ts:189-226) for the active release named in
/// `active.json`. None: no managed release is active. The withdrawn-version check of the model
/// manifest is not carried.
fn managed_release(managed: &Path) -> Option<Result<ResolvedRuntime, &'static str>> {
    let active = managed.join("active.json");
    if !active.exists() {
        return None;
    }
    // A UTF-8 BOM (a record saved by a Windows editor) is not JSON; it is dropped
    // (fuck-powershell `windows-utf8-bom-json-parse`).
    let read = |path: &Path| -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(text.strip_prefix('\u{FEFF}').unwrap_or(&text)).ok()
    };
    let Some(release_id) = read(&active)
        .and_then(|v| v.get("releaseId")?.as_str().map(str::to_owned))
        .filter(|id| {
            id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    else {
        return Some(Err(UNREADABLE));
    };
    let directory = managed.join("versions").join(&release_id);
    let Some(record) = read(&directory.join(RELEASE_RECORD)) else {
        return Some(Err(UNREADABLE));
    };
    let windows = cfg!(windows);
    let file = |key: &str| -> Option<(String, u64)> {
        let entry = record.get(key)?;
        Some((
            entry.get("name")?.as_str()?.to_owned(),
            entry.get("bytes")?.as_u64().filter(|b| *b > 0)?,
        ))
    };
    let version = record
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let complete = || -> Option<ResolvedRuntime> {
        if record.get("releaseId")?.as_str()? != release_id {
            return None;
        }
        let (name, bytes) = file("executable")?;
        let harness = record.get("harness").filter(|h| !h.is_null());
        match harness {
            None if name != if windows { "agy.exe" } else { "antigravity" } => return None,
            None => {}
            Some(_) => {
                let (harness, harness_bytes) = file("harness")?;
                if name != crate::agents::antigravity::RUNTIME_PROGRAM
                    || harness != crate::agents::antigravity::HARNESS_FILE
                    || !executable_with_size(&directory.join(&harness), harness_bytes)
                {
                    return None;
                }
            }
        }
        let executable = directory.join(&name);
        executable_with_size(&executable, bytes).then(|| ResolvedRuntime {
            executable,
            version: version.map(str::to_owned),
            managed: true,
        })
    };
    Some(complete().ok_or(MANAGED_INCOMPLETE))
}

/// v1 `AntigravityInstallation.resolve` (AntigravityInstallation.ts:272-308): the custom
/// executable; else the active managed release under `managed` (GOAT 2's own data dir, never
/// another app's); else the runtime and then `agy` on PATH. Err: v1's resolve detail.
pub fn resolve_antigravity_runtime(
    custom: Option<&Path>,
    default_program: &Path,
    env: &std::collections::BTreeMap<String, String>,
    managed: Option<&Path>,
) -> Result<ResolvedRuntime, &'static str> {
    if let Some(custom) = custom.filter(|c| !c.as_os_str().is_empty()) {
        return resolve_executable(custom, None, env)
            .map(ResolvedRuntime::external)
            .ok_or(CUSTOM_MISSING);
    }
    if let Some(release) = managed.and_then(managed_release) {
        return release;
    }
    if let Some(found) = [default_program, Path::new("agy")]
        .into_iter()
        .find_map(|candidate| resolve_executable(candidate, None, env))
    {
        return Ok(ResolvedRuntime::external(found));
    }
    // Installed by hand where the PATH of an app started outside a terminal does not reach:
    // Google's installer (`~/.local/bin`), a Node manager, or Homebrew.
    #[cfg(unix)]
    {
        let home = env.get("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        let dirs = home
            .iter()
            .flat_map(|home| {
                super::super::support::USER_BIN_DIRS
                    .iter()
                    .map(|d| home.join(d))
            })
            .chain(
                super::super::support::SYSTEM_BIN_DIRS
                    .iter()
                    .map(PathBuf::from),
            );
        for dir in dirs {
            if let Some(found) = resolve_executable(&dir.join("agy"), None, env) {
                return Ok(ResolvedRuntime::external(found));
            }
        }
    }
    Err(NOT_INSTALLED)
}

/// [resolve_antigravity_runtime] without a managed directory.
pub fn resolve_antigravity_executable(
    custom: Option<&Path>,
    default_program: &Path,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<PathBuf, &'static str> {
    resolve_antigravity_runtime(custom, default_program, env, None).map(|r| r.executable)
}
