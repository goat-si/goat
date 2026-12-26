//! Windows: which install a runtime binary belongs to, and how GOAT updates it there, without a
//! shell.
//!
//! The POSIX probe ([super::runtime_install::probe_script]) runs under `sh`, which Windows does not
//! have, so this machine's runtimes used to be refused outright ("GOAT cannot tell how runtimes
//! are installed on Windows yet"). Here the same facts are gathered in-process: each runtime
//! program is looked up on the host's PATH with PATHEXT, as Windows itself would start it, next to
//! the binary the provider probe recorded; an npm global install is recognized by its own layout
//! (the shim beside `node_modules\<package>\package.json`, or a binary inside that package) and its
//! version read from that `package.json`; a native binary's version comes from `--version`.
//!
//! Updates start native programs only: an npm install updates through
//! `node.exe <npm-cli.js> install -g --prefix <prefix> <package>@<version>` with the npm whose
//! `prefix -g` is that prefix (GOAT 1 maintenanceResolver.ts:447-551 updates through the owning npm
//! with `--prefix` too), and Claude Code's native Windows install updates itself (`claude.exe update`).
//! Every other install (winget, Scoop, Chocolatey, Volta, pnpm, bun, WindowsApps, OpenCodex) is
//! refused with the reason and the command that owns it.
//!
//! The probe takes PATH and PATHEXT as inputs and uses the platform's own path rules, so its tests
//! run on any machine with fake binaries.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::runtime_install::{
    BunFacts, Candidate, InstallKind, NpmFacts, OPENCODEX, ProbeFacts, RUNTIME_PROGRAMS,
    RuntimeInstall, RuntimeLocations, Source, VitePlusFacts, is_cursor_ide_launcher, is_grok_cli,
    is_plan_token, link_child_kind, npm_package, parse_link_child_status, program_aliases,
    program_of, same_windows_npm_shim_pair,
};

/// Why an unrecognized OpenCodex install is not updated on Windows.
pub const OPENCODEX_WINDOWS: &str =
    "GOAT does not update this OpenCodex install on Windows yet; run ocx update on that machine.";

/// How long a `--version` or `npm prefix -g` may take.
const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// The npm shim Windows starts by PATHEXT (`codex.cmd`; its `.ps1` and extensionless siblings are
/// for PowerShell and POSIX shells).
const SHIM_EXTENSIONS: &[&str] = &["cmd"];

/// `C:\...`, `C:/...` or `\\server\share`.
#[must_use]
pub fn is_windows_absolute(text: &str) -> bool {
    let b = text.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    (b.len() >= 2 && sep(b[0]) && sep(b[1]))
        || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && sep(b[2]))
}

/// A path compared the way Windows compares it: separators as `/`, ASCII case folded, no
/// trailing separator.
#[must_use]
pub fn normalized(path: &str) -> String {
    let mut text = path.replace('\\', "/").to_ascii_lowercase();
    while text.len() > 1 && text.ends_with('/') {
        text.pop();
    }
    text
}

#[path = "runtime_install_windows_classify.rs"]
mod classify;
pub use classify::classify;

// ---------------------------------------------------------------------------------------------
// Finding the candidates (filesystem only)
// ---------------------------------------------------------------------------------------------

/// PATHEXT's extensions in order, lower-cased without the dot (`exe`, `cmd`); Windows' default when
/// unset or empty.
#[must_use]
pub fn path_extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let raw = pathext.map(OsStr::to_string_lossy).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for entry in raw.split(';') {
        let Some(ext) = entry.trim().strip_prefix('.') else {
            continue;
        };
        let ext = ext.to_ascii_lowercase();
        if (1..=8).contains(&ext.len())
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            && !out.contains(&ext)
        {
            out.push(ext);
        }
    }
    if out.is_empty() {
        ["com", "exe", "bat", "cmd"].map(String::from).to_vec()
    } else {
        out
    }
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// PATH's absolute folders in order, each trimmed (`C:\a; C:\b` is two folders, as Windows reads it).
fn path_dirs(path: &OsStr) -> Vec<PathBuf> {
    goat2_engine_api::path_env::split_paths(path)
        .map(|dir| {
            let text = dir.to_string_lossy();
            if text.trim() == text {
                dir
            } else {
                PathBuf::from(text.trim())
            }
        })
        .filter(|dir| dir.is_absolute())
        .collect()
}

/// Every file on `path` Windows would start for `program`, in PATH order: per absolute folder the
/// first PATHEXT hit (lower- or upper-case extension, as a case-sensitive folder may hold either).
/// A `.ps1` hit (PATHEXT listing `.PS1` before `.CMD`) is the npm cmd-shim `.cmd` beside it whose
/// target exists, which GOAT's launcher starts in its place (goat2-engine-acp windows_shim::resolve);
/// otherwise the `.ps1` stays, and [classify] says why it is not updated.
#[must_use]
pub fn path_hits(program: &str, path: &OsStr, extensions: &[String]) -> Vec<PathBuf> {
    let mut hits = Vec::new();
    for dir in path_dirs(path) {
        let hit = extensions.iter().find_map(|ext| {
            [ext.clone(), ext.to_ascii_uppercase()]
                .into_iter()
                .map(|e| dir.join(format!("{program}.{e}")))
                .find(|p| p.is_file())
        });
        let hit = hit.map(|hit| {
            if extension_of(&hit) != "ps1" {
                return hit;
            }
            ["cmd", "CMD"]
                .into_iter()
                .map(|e| dir.join(format!("{program}.{e}")))
                .find(|p| p.is_file())
                .filter(|shim| npm_shim_with_target(shim))
                .unwrap_or(hit)
        });
        if let Some(hit) = hit
            && !hits.contains(&hit)
        {
            hits.push(hit);
        }
    }
    hits
}

/// [path_hits] in the order a launch by bare name meets them: std starts the first
/// `<program>.exe` on PATH, else in `std_folders` (goat2_engine_api::windows_installs::std_native),
/// whatever PATHEXT says and however many `.cmd` shims come before it, so that one is first.
#[must_use]
pub fn launch_order(
    program: &str,
    path: &OsStr,
    extensions: &[String],
    std_folders: &[String],
) -> Vec<PathBuf> {
    let hits = path_hits(program, path, extensions);
    let is_file = |p: &Path| p.is_file();
    let native = path_dirs(path)
        .iter()
        .flat_map(|dir| {
            [
                dir.join(format!("{program}.exe")),
                dir.join(format!("{program}.EXE")),
            ]
        })
        .find(|p| p.is_file())
        .or_else(|| {
            goat2_engine_api::windows_installs::std_native(program, None, std_folders, &is_file)
        });
    let Some(native) = native else {
        return hits;
    };
    let mut out = vec![native.clone()];
    out.extend(hits.into_iter().filter(|hit| *hit != native));
    out
}

/// The real path of `path` without Windows' verbatim prefix (`\\?\C:\..` -> `C:\..`); empty when it
/// cannot be resolved.
#[must_use]
pub fn real_path(path: &Path) -> String {
    let Ok(real) = std::fs::canonicalize(path) else {
        return String::new();
    };
    let text = real.to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

/// If `path` is an extensionless or `.ps1` npm shim with a sibling `<stem>.cmd` npm cmd-shim
/// pointing to an existing target, returns that `.cmd` shim (e.g. `AppData\Roaming\npm\ocx` ->
/// `AppData\Roaming\npm\ocx.cmd`).
#[must_use]
pub fn resolve_windows_npm_shim(path: &Path) -> Option<PathBuf> {
    let ext = extension_of(path);
    if !ext.is_empty() && ext != "ps1" {
        return None;
    }
    let dir = path.parent()?;
    let stem = path.file_stem()?.to_string_lossy();
    if stem.is_empty() {
        return None;
    }
    ["cmd", "CMD"]
        .into_iter()
        .map(|e| dir.join(format!("{stem}.{e}")))
        .find(|p| p.is_file() && npm_shim_with_target(p))
}

/// Verifies whether the current user can create and delete files inside `dir` using a real atomic
/// probe file (never `metadata().permissions().readonly()`, which false-positives on Windows
/// directories that carry the cosmetic read-only attribute).
#[must_use]
pub fn dir_writable(dir: &Path) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if !dir.is_dir() {
        return false;
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(".goat2-write-probe-{}-{seq}", std::process::id()));
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe);
    match created {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Whether `prefix` (and its `node_modules` folder, if present) is writable by this user.
#[must_use]
pub fn npm_prefix_writable(prefix: &Path) -> bool {
    if !dir_writable(prefix) {
        return false;
    }
    let modules = prefix.join("node_modules");
    !modules.is_dir() || dir_writable(&modules)
}

/// The npm prefix that owns `package` for a candidate: the folder before
/// `node_modules\<package>\` in its real path (a binary inside the package), else the shim's own folder
/// when it holds `node_modules\<package>\package.json` and the shim itself starts that package
/// (npm's cmd-shim names `node_modules\<package>\...` in the `.cmd`, `.ps1` and extensionless
/// shims), so another program of the same name beside an npm folder is not taken for it. The
/// package's `package.json` must name it.
#[must_use]
pub fn npm_prefix_of(command: &Path, real: &str, package: &str) -> Option<PathBuf> {
    let norm = normalized(real);
    let segment = format!("/node_modules/{}/", package.to_ascii_lowercase());
    let prefix = if let Some(index) = norm.find(&segment) {
        let before = &norm[..index];
        if before.is_empty() || before.contains("/node_modules/") {
            return None;
        }
        // Cut the original (case-preserved) text at the same character count.
        PathBuf::from(&real[..index])
    } else {
        let shim = if SHIM_EXTENSIONS.contains(&extension_of(command).as_str()) {
            command.to_path_buf()
        } else {
            resolve_windows_npm_shim(command)?
        };
        if !shim_starts(&shim, package) {
            return None;
        }
        shim.parent()?.to_path_buf()
    };
    package_version(&prefix, package)?;
    Some(prefix)
}

/// Whether the shim at `command` (its first 64 KiB) is npm's cmd-shim starting a file inside
/// `node_modules\<package>\` ([npm_cmd_shim_target]).
fn shim_starts(command: &Path, package: &str) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(command) else {
        return false;
    };
    let mut head = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut head).is_err() {
        return false;
    }
    npm_cmd_shim_target(&String::from_utf8_lossy(&head)).is_some_and(|target| {
        target.starts_with(&format!("node_modules/{}/", package.to_ascii_lowercase()))
    })
}

/// The file npm's cmd-shim starts, relative to the shim's folder, as a lower-case `/`-separated
/// path (`node_modules/@openai/codex/bin/codex.js`), read from the shim's last command line, which
/// cmd-shim writes as `... "%dp0%\<target>" %*` (older versions: `"%~dp0\<target>"`). None for
/// anything else, so a same-named script that only mentions a package is not taken for npm's.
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

fn package_json(prefix: &Path, package: &str) -> PathBuf {
    let mut path = prefix.join("node_modules");
    for part in package.split('/') {
        path.push(part);
    }
    path.join("package.json")
}

/// The `version` in `<prefix>\node_modules\<package>\package.json` when that file names `package`.
#[must_use]
pub fn package_version(prefix: &Path, package: &str) -> Option<String> {
    let text = std::fs::read_to_string(package_json(prefix, package)).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    if json.get("name").and_then(serde_json::Value::as_str) != Some(package) {
        return None;
    }
    json.get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The npms that may own `prefix`: the npm installed into the prefix itself (`npm i -g npm`), then the
/// npm beside each node.exe on PATH. Each is (node.exe, npm-cli.js). A node.exe that is a link
/// (WinGet Links, an nvm-windows or fnm junction) counts by its real file, and a Scoop shim by the
/// `path =` its `.shim` names; shims GOAT cannot read (Volta, Chocolatey, mise) are asked by
/// [npm_facts] (`process.execPath`).
#[must_use]
pub fn npm_candidates(
    prefix: &Path,
    path: &OsStr,
    extensions: &[String],
) -> Vec<(PathBuf, PathBuf)> {
    let mut nodes: Vec<PathBuf> = Vec::new();
    for hit in path_hits("node", path, extensions)
        .into_iter()
        .filter(|n| matches!(extension_of(n).as_str(), "exe" | "com"))
    {
        for node in static_nodes(&hit) {
            if !nodes.contains(&node) {
                nodes.push(node);
            }
        }
    }
    let mut out = Vec::new();
    if let (Some(node), Some(cli)) = (nodes.first(), npm_cli_in(prefix)) {
        out.push((node.clone(), cli));
    }
    for node in &nodes {
        if let Some(cli) = node.parent().and_then(npm_cli_in)
            && !out.iter().any(|(_, c)| *c == cli)
        {
            out.push((node.clone(), cli));
        }
    }
    out
}

/// The node.exe files a PATH hit stands for without running it: its real file (a link), the program
/// its Scoop `.shim` names, then the hit itself.
fn static_nodes(hit: &Path) -> Vec<PathBuf> {
    let real = Some(PathBuf::from(real_path(hit))).filter(|r| !r.as_os_str().is_empty());
    [real, scoop_shim_target(hit), Some(hit.to_path_buf())]
        .into_iter()
        .flatten()
        .collect()
}

fn npm_cli_in(root: &Path) -> Option<PathBuf> {
    let cli = root
        .join("node_modules")
        .join("npm")
        .join("bin")
        .join("npm-cli.js");
    cli.is_file().then_some(cli)
}

/// The program a Scoop shim (`<name>.exe` beside `<name>.shim`) starts: the shim file's
/// `path = "<program>"` line, when that program exists.
#[must_use]
pub fn scoop_shim_target(shim: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(shim.with_extension("shim")).ok()?;
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("path") {
            return None;
        }
        let value = value.trim().trim_matches('"').trim();
        let target = PathBuf::from(value);
        (target.is_absolute() && target.is_file()).then_some(target)
    })
}

// ---------------------------------------------------------------------------------------------
// Running native programs
// ---------------------------------------------------------------------------------------------

/// A runtime program GOAT starts directly (on Windows, and for this machine's own `ocx`): no console window (the host
/// runs without one), no stdin, and without the host's runtime environment (its identity, ports and tokens).
pub fn native_command(program: &Path) -> Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut cmd = Command::new(program);
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_console_window();
    cmd
}

/// Runs `program args` with PATH set to `path`; its stdout, or None when it failed or timed out.
async fn read_output(program: &Path, args: &[&OsStr], path: &OsStr) -> Option<String> {
    let mut cmd = native_command(program);
    cmd.args(args).env("PATH", path).kill_on_drop(true);
    let output = tokio::time::timeout(
        READ_TIMEOUT,
        goat2_engine_api::spawn_guard::tokio_output_in_tree(&mut cmd),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Whether `shim` is an npm cmd-shim ([npm_cmd_shim_target]) whose target file exists.
fn npm_shim_with_target(shim: &Path) -> bool {
    use std::io::Read;
    let (Some(dir), Ok(file)) = (shim.parent(), std::fs::File::open(shim)) else {
        return false;
    };
    let mut head = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut head).is_err() {
        return false;
    }
    npm_cmd_shim_target(&String::from_utf8_lossy(&head)).is_some_and(|rel| dir.join(rel).is_file())
}

/// The npm facts of a prefix: the first npm (of [npm_candidates]) whose `prefix -g` is the prefix;
/// else the last answer seen, so the refusal can say what npm reported. Both sides are compared as
/// real paths (a junction such as nvm-windows' `C:\nvm4w\nodejs`, an 8.3 short name). Without an npm
/// beside any node.exe GOAT can read, each node on PATH is asked where it really is
/// (`node -p process.execPath`), which sees through Volta, Chocolatey and mise shims.
async fn npm_facts(prefix: &Path, path: &OsStr, extensions: &[String]) -> NpmFacts {
    let mut facts = NpmFacts {
        prefix: prefix.to_string_lossy().into_owned(),
        npm_present: false,
        reported_prefix: String::new(),
        node: None,
        npm_cli: None,
        path_npm: None,
        writable: npm_prefix_writable(prefix),
    };
    let mut candidates = npm_candidates(prefix, path, extensions);
    // A shim GOAT cannot read may own the prefix although another node on PATH has an npm.
    for found in exec_path_candidates(prefix, path, extensions).await {
        if !candidates.iter().any(|(_, cli)| *cli == found.1) {
            candidates.push(found);
        }
    }
    let own = same_path_key(&facts.prefix);
    for (node, cli) in candidates {
        let path_with_node = with_first(node.parent(), path);
        let reported = read_output(
            &node,
            &[cli.as_os_str(), OsStr::new("prefix"), OsStr::new("-g")],
            &path_with_node,
        )
        .await
        .and_then(|out| {
            out.lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default();
        facts.npm_present = true;
        facts.node = Some(node.to_string_lossy().into_owned());
        facts.npm_cli = Some(cli.to_string_lossy().into_owned());
        let matched = !reported.is_empty() && same_path_key(&reported) == own;
        facts.reported_prefix = reported;
        if matched {
            break;
        }
    }
    facts
}

/// A path as Windows compares it ([normalized]), through its real path when it resolves.
fn same_path_key(path: &str) -> String {
    let real = real_path(Path::new(path));
    normalized(if real.is_empty() { path } else { &real })
}

/// For each node.exe on PATH with no npm beside it or beside the file it links or shims to (Volta,
/// Chocolatey, mise), the npm beside the real node it reports (`node -p process.execPath`).
async fn exec_path_candidates(
    prefix: &Path,
    path: &OsStr,
    extensions: &[String],
) -> Vec<(PathBuf, PathBuf)> {
    let mut nodes: Vec<PathBuf> = Vec::new();
    for hit in path_hits("node", path, extensions)
        .into_iter()
        .filter(|n| matches!(extension_of(n).as_str(), "exe" | "com"))
    {
        if static_nodes(&hit)
            .iter()
            .any(|node| node.parent().and_then(npm_cli_in).is_some())
        {
            continue;
        }
        let path_with_node = with_first(hit.parent(), path);
        let Some(out) = read_output(
            &hit,
            &[OsStr::new("-p"), OsStr::new("process.execPath")],
            &path_with_node,
        )
        .await
        else {
            continue;
        };
        let Some(node) = out
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(PathBuf::from)
            .filter(|n| n.is_absolute() && n.is_file())
        else {
            continue;
        };
        if !nodes.contains(&node) {
            nodes.push(node);
        }
    }
    let mut out = Vec::new();
    if let (Some(node), Some(cli)) = (nodes.first(), npm_cli_in(prefix)) {
        out.push((node.clone(), cli));
    }
    for node in &nodes {
        if let Some(cli) = node.parent().and_then(npm_cli_in)
            && !out.iter().any(|(_, c)| *c == cli)
        {
            out.push((node.clone(), cli));
        }
    }
    out
}

/// `path` with `first` in front (npm runs node for package scripts, so its node comes first).
fn with_first(first: Option<&Path>, path: &OsStr) -> OsString {
    let mut dirs: Vec<PathBuf> = first.map(Path::to_path_buf).into_iter().collect();
    dirs.extend(goat2_engine_api::path_env::split_paths(path));
    std::env::join_paths(dirs).unwrap_or_else(|_| path.to_os_string())
}

fn bun_facts_windows(
    command: &Path,
    real: &str,
    package: Option<&str>,
    path: &OsStr,
    extensions: &[String],
) -> Option<(BunFacts, Option<String>)> {
    let norm_real = normalized(real);
    let bun_env = std::env::var_os("BUN_INSTALL")
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.is_empty());

    let root = if let Some(idx) = norm_real.find("/install/global/node_modules/") {
        let before = &norm_real[..idx];
        let matches_bun = before.ends_with("/.bun")
            || bun_env
                .as_deref()
                .is_some_and(|env| normalized(env) == before);
        matches_bun.then(|| PathBuf::from(&real[..idx]))
    } else if let Some(parent) = command.parent() {
        let p_norm = normalized(&parent.to_string_lossy());
        if p_norm.ends_with("/.bun/bin")
            || bun_env
                .as_deref()
                .is_some_and(|env| format!("{}/bin", normalized(env)) == p_norm)
        {
            parent.parent().map(Path::to_path_buf)
        } else {
            None
        }
    } else {
        None
    }?;

    let root_real = real_path(&root);
    let bun_exe = ["bun.exe", "bun.EXE"]
        .into_iter()
        .map(|name| root.join("bin").join(name))
        .find(|p| p.is_file())
        .or_else(|| {
            path_hits("bun", path, extensions)
                .into_iter()
                .find(|p| matches!(extension_of(p).as_str(), "exe" | "com"))
        })
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let global_root = root.join("install").join("global");
    let (pkg_name, pkg_ver) = if let Some(package) = package {
        match package_version(&global_root, package) {
            Some(ver) => (package.to_owned(), Some(ver)),
            None => (String::new(), None),
        }
    } else {
        (String::new(), None)
    };

    Some((
        BunFacts {
            root: root.to_string_lossy().into_owned(),
            root_real,
            bun: bun_exe,
            link: String::new(),
            package_name: pkg_name,
        },
        pkg_ver,
    ))
}

fn vite_plus_facts_windows(
    command: &Path,
    real: &str,
    path: &OsStr,
    extensions: &[String],
) -> Option<VitePlusFacts> {
    let cmd_str = command.to_string_lossy();
    let norm_real = normalized(real);
    let norm_cmd = normalized(&cmd_str);
    let root = [
        (real, norm_real.as_str(), "/.vite-plus/"),
        (real, norm_real.as_str(), "/vite-plus/"),
        (cmd_str.as_ref(), norm_cmd.as_str(), "/.vite-plus/"),
        (cmd_str.as_ref(), norm_cmd.as_str(), "/vite-plus/"),
    ]
    .into_iter()
    .find_map(|(orig, norm, marker)| {
        let idx = norm.find(marker)?;
        Some(PathBuf::from(&orig[..idx + marker.len() - 1]))
    })?;

    let mut vp_candidates = vec![root.join("bin").join("vp.exe")];
    if let Some(parent) = command.parent() {
        vp_candidates.push(parent.join("vp.exe"));
    }
    let vp_exe = vp_candidates
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| {
            path_hits("vp", path, extensions)
                .into_iter()
                .find(|p| matches!(extension_of(p).as_str(), "exe" | "com"))
        })
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let package_name = norm_real
        .find("/node_modules/")
        .and_then(|idx| {
            let after = &real[idx + "/node_modules/".len()..];
            let mut parts = after.split(['/', '\\']).filter(|s| !s.is_empty());
            let seg1 = parts.next()?;
            let mut pkg_dir = PathBuf::from(&real[..idx]).join("node_modules").join(seg1);
            if seg1.starts_with('@') {
                pkg_dir.push(parts.next()?);
            }
            let text = std::fs::read_to_string(pkg_dir.join("package.json")).ok()?;
            let json: serde_json::Value = serde_json::from_str(&text).ok()?;
            json.get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default();

    Some(VitePlusFacts {
        vp: vp_exe,
        package_name,
    })
}

async fn candidate(
    runtime: &str,
    source: Source,
    command: &Path,
    path: &OsStr,
    extensions: &[String],
) -> Candidate {
    let real = real_path(command);
    let mut cand = Candidate {
        runtime: runtime.to_owned(),
        source,
        command: command.to_string_lossy().into_owned(),
        real: real.clone(),
        version_text: String::new(),
        npm: None,
        desktop_cli: None,
        bun: None,
        vite_plus: None,
        brew: None,
        empty_version_exit_zero: false,
        link_child: None,
        writable: None,
        windows: true,
    };
    if real.is_empty() {
        return cand;
    }
    if runtime == OPENCODEX
        && extension_of(command) == "exe"
        && command
            .parent()
            .is_some_and(|dir| dir.join("opencodex-desktop.exe").is_file())
    {
        cand.desktop_cli = Some(cand.command.clone());
    }
    cand.vite_plus = vite_plus_facts_windows(command, &real, path, extensions);
    if let Some((bun, pkg_ver)) =
        bun_facts_windows(command, &real, npm_package(runtime), path, extensions)
    {
        cand.bun = Some(bun);
        if let Some(ver) = pkg_ver {
            cand.version_text = ver;
            return cand;
        }
    }
    if let Some(package) = npm_package(runtime)
        && let Some(prefix) = npm_prefix_of(command, &real, package)
    {
        cand.version_text = package_version(&prefix, package).unwrap_or_default();
        cand.npm = Some(npm_facts(&prefix, path, extensions).await);
        return cand;
    }
    if runtime == OPENCODEX
        && extension_of(command) == "exe"
        && cand.desktop_cli.is_none()
        && cand.vite_plus.is_none()
    {
        let real_dir = Path::new(&real).parent();
        let cmd_dir = command.parent();
        let real_ok = real_dir.is_some_and(dir_writable);
        let cmd_ok = match (cmd_dir, real_dir) {
            (Some(c), Some(r)) if c == r => real_ok,
            (Some(c), _) => dir_writable(c),
            (None, _) => false,
        };
        cand.writable = Some(real_ok && cmd_ok);
    }
    let (ver, empty_zero) = native_version_probe(command, path).await;
    cand.version_text = ver;
    cand.empty_version_exit_zero = empty_zero;
    cand
}

/// Everything the Windows probe finds for this machine: per runtime the binary the provider probe
/// recorded and the PATH's hits, under `path` (the recorded login PATH, else the host's own).
pub async fn probe(
    path: &OsStr,
    pathext: Option<&OsStr>,
    record: Option<RuntimeLocations>,
) -> ProbeFacts {
    let std_folders = if cfg!(windows) {
        goat2_engine_api::windows_installs::host_std_folders()
    } else {
        Vec::new()
    };
    let link_children = if cfg!(windows) {
        link_child_files(
            std::env::var_os("LOCALAPPDATA").as_deref(),
            std::env::var_os("USERPROFILE").as_deref(),
        )
    } else {
        Vec::new()
    };
    probe_in(path, pathext, record, &std_folders, &link_children).await
}

/// Where OpenCodex Remote Link puts `ocx-child.exe`, in the order its Home tries them (OpenCodex
/// src/link/remote-windows.ts): a copy placed by hand in `%USERPROFILE%\.local\bin`, then the planted
/// one in `%USERPROFILE%\.cache\opencodex\bin` or `%LOCALAPPDATA%\opencodex\bin`. PATH comes after.
#[must_use]
pub fn link_child_files(
    local_app_data: Option<&OsStr>,
    user_profile: Option<&OsStr>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(profile) = user_profile.filter(|p| !p.is_empty()).map(Path::new) {
        out.push(profile.join(".local").join("bin").join("ocx-child.exe"));
        out.push(
            profile
                .join(".cache")
                .join("opencodex")
                .join("bin")
                .join("ocx-child.exe"),
        );
    }
    if let Some(local) = local_app_data.filter(|p| !p.is_empty()).map(Path::new) {
        out.push(local.join("opencodex").join("bin").join("ocx-child.exe"));
    }
    out
}

/// [probe] with the folders std searches after PATH for a native `<program>.exe` ([launch_order]).
/// `link_child_files` are the fixed places of OpenCodex Remote Link's `ocx-child.exe` ([link_child_files]).
pub async fn probe_in(
    path: &OsStr,
    pathext: Option<&OsStr>,
    record: Option<RuntimeLocations>,
    std_folders: &[String],
    link_child_files: &[PathBuf],
) -> ProbeFacts {
    let extensions = path_extensions(pathext);
    let mut facts = ProbeFacts {
        record: record.clone(),
        platform: super::fleet_latest::local_platform(),
        ..ProbeFacts::default()
    };
    for (runtime, recorded) in record.iter().flat_map(|r| r.binaries.iter()) {
        let file = PathBuf::from(recorded);
        if program_of(runtime).is_some() && file.is_file() {
            let file = resolve_windows_npm_shim(&file).unwrap_or(file);
            facts
                .candidates
                .push(candidate(runtime, Source::Provider, &file, path, &extensions).await);
        }
    }
    for (runtime, _) in RUNTIME_PROGRAMS {
        let aliases = program_aliases(runtime);
        if *runtime == "cursor" {
            let mut hits: Vec<(&str, PathBuf)> = Vec::new();
            for program in aliases {
                for hit in launch_order(program, path, &extensions, std_folders) {
                    if !hits.iter().any(|(_, existing)| *existing == hit) {
                        hits.push((program, hit));
                    }
                }
            }
            let mut primary_cmd: Option<(&str, String, bool)> = None;
            for (program, hit) in hits.into_iter().take(8) {
                if matches!(primary_cmd, Some((primary_alias, _, false)) if program != primary_alias)
                {
                    continue;
                }
                let mut cand = candidate(runtime, Source::Path, &hit, path, &extensions).await;
                if is_cursor_ide_launcher(&cand) || is_grok_cli(&cand) {
                    continue;
                }
                if let Some((primary_alias, first_str, primary_empty)) = primary_cmd.as_mut() {
                    if program == *primary_alias {
                        let other_str = cand.command.clone();
                        if same_windows_npm_shim_pair(first_str, &other_str) {
                            continue;
                        }
                        facts
                            .also
                            .push(((*runtime).to_owned(), other_str, cand.real.clone()));
                    }
                    if *primary_empty && !cand.version_text.is_empty() {
                        cand.source = Source::Next;
                        *primary_empty = false;
                        facts.candidates.push(cand);
                    }
                } else {
                    primary_cmd =
                        Some((program, cand.command.clone(), cand.version_text.is_empty()));
                    facts.candidates.push(cand);
                }
            }
            continue;
        }
        let mut primary: Option<(PathBuf, Vec<PathBuf>)> = None;
        let mut alt_hits: Vec<PathBuf> = Vec::new();
        for program in aliases {
            let hits = launch_order(program, path, &extensions, std_folders);
            if hits.is_empty() {
                continue;
            }
            if primary.is_none() {
                let mut iter = hits.into_iter();
                if let Some(first) = iter.next() {
                    primary = Some((first, iter.collect()));
                }
            } else if let Some(alt) = hits.into_iter().next() {
                alt_hits.push(alt);
            }
        }
        let Some((first, rest)) = primary else {
            continue;
        };
        let first_str = first.to_string_lossy().into_owned();
        facts
            .candidates
            .push(candidate(runtime, Source::Path, &first, path, &extensions).await);
        for alt in alt_hits {
            if alt != first {
                facts
                    .candidates
                    .push(candidate(runtime, Source::Next, &alt, path, &extensions).await);
            }
        }
        for other in rest {
            let other_str = other.to_string_lossy().into_owned();
            if same_windows_npm_shim_pair(&first_str, &other_str) {
                continue;
            }
            facts
                .also
                .push(((*runtime).to_owned(), other_str, real_path(&other)));
        }
    }
    // OpenCodex Remote Link's agent: its fixed places, then PATH; each read natively (its
    // version and `status --json`), never run otherwise.
    let mut children: Vec<PathBuf> = link_child_files
        .iter()
        .filter(|file| file.is_file())
        .cloned()
        .collect();
    for hit in launch_order("ocx-child", path, &extensions, std_folders) {
        if extension_of(&hit) == "exe" && !children.contains(&hit) {
            children.push(hit);
        }
    }
    for file in children {
        let mut cand = candidate(OPENCODEX, Source::LinkChild, &file, path, &extensions).await;
        let status = read_output(&file, &[OsStr::new("status"), OsStr::new("--json")], path).await;
        cand.link_child = Some(parse_link_child_status(status.as_deref().unwrap_or("")));
        facts.candidates.push(cand);
    }
    facts
}

#[path = "runtime_install_windows_update.rs"]
mod update;
pub use update::{
    NativeUpdate, claude_direct_retry, current_version, desktop_headless, plan_command,
    update_command, update_command_with_plan,
};

#[cfg(test)]
#[path = "runtime_install_windows_tests.rs"]
mod tests;

#[path = "runtime_install_windows_version.rs"]
mod version;
pub use version::native_version;
#[cfg(test)]
use version::version_lines;
use version::{native_output, native_version_probe};
