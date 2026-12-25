//! Finding the Antigravity runtime: a custom executable, the managed release, or one on PATH
//! (v1 AntigravityInstallation.ts:154-308).

use super::*;

/// The runtime a probe or session uses (v1 `AntigravityExecutable` without the harness).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRuntime {
    pub executable: PathBuf,
    /// Known without starting it only for a managed release (its install record).
    pub version: Option<String>,
    pub managed: bool,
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
    let external = |executable| ResolvedRuntime {
        executable,
        version: None,
        managed: false,
    };
    if let Some(custom) = custom.filter(|c| !c.as_os_str().is_empty()) {
        return resolve_executable(custom, None, env)
            .map(external)
            .ok_or(CUSTOM_MISSING);
    }
    if let Some(release) = managed.and_then(managed_release) {
        return release;
    }
    if let Some(found) = [default_program, Path::new("agy")]
        .into_iter()
        .find_map(|candidate| resolve_executable(candidate, None, env))
    {
        return Ok(external(found));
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
                return Ok(external(found));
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
