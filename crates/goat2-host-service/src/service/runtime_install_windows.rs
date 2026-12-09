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
    Candidate, InstallKind, NpmFacts, OPENCODEX, ProbeFacts, RUNTIME_PROGRAMS, RuntimeInstall,
    RuntimeLocations, Source, npm_package, program_aliases, program_of,
};

/// Why OpenCodex is not updated on Windows: its pinned update runs through its own POSIX
/// launcher flow (plan, then `ocx update --expect-plan` under `sh`).
pub const OPENCODEX_WINDOWS: &str =
    "GOAT does not update OpenCodex on Windows yet; run ocx update on that machine.";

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

/// What a candidate's real path says about who installed it (mirrors runtime_install's
/// managed_elsewhere for the Windows managers).
fn managed_elsewhere(name: &str, command: &str, real: &str) -> Option<String> {
    let norm = normalized(real);
    let has = |needle: &str| norm.contains(needle);
    if has("/microsoft/winget/packages/") || has("/microsoft/winget/links/") {
        return Some(format!(
            "{name} at {command} was installed with winget; update it with winget upgrade."
        ));
    }
    if has("/scoop/shims/") || has("/scoop/apps/") {
        return Some(format!(
            "{name} at {command} is managed by Scoop; update it with scoop update."
        ));
    }
    if has("/chocolatey/") {
        return Some(format!(
            "{name} at {command} is managed by Chocolatey; update it with choco upgrade."
        ));
    }
    if has("/volta/") {
        return Some(format!(
            "{name} at {command} is managed by Volta; update it with volta install."
        ));
    }
    if has("/pnpm/") || has("/.pnpm/") {
        return Some(format!(
            "{name} at {command} was installed with pnpm; update it with pnpm."
        ));
    }
    if has("/.bun/") {
        return Some(format!(
            "{name} at {command} was installed with bun; update it with bun."
        ));
    }
    if has("/windowsapps/") {
        return Some(format!(
            "{name} at {command} is a Microsoft Store app; the Store updates it."
        ));
    }
    if has("/mise/") {
        return Some(format!(
            "{name} at {command} is managed by mise; update it with mise."
        ));
    }
    None
}

fn npm_kind(name: &str, cand: &Candidate, npm: &NpmFacts, package: &'static str) -> InstallKind {
    let prefix = &npm.prefix;
    let (Some(node), Some(npm_cli)) = (npm.node.as_ref(), npm.npm_cli.as_ref()) else {
        return InstallKind::Refused(format!(
            "{name} is an npm package under {prefix}, but GOAT found no npm (node.exe with npm-cli.js) to update it with."
        ));
    };
    // The update passes `--prefix <prefix>` (update_command), so an npm whose own global prefix is
    // elsewhere (a user .npmrc prefix=, #4746) still installs where this binary lives; the npm of
    // the prefix itself is preferred when one answers with it (npm_facts).
    let _ = cand;
    InstallKind::WindowsNpm {
        prefix: prefix.clone(),
        package,
        node: node.clone(),
        npm_cli: npm_cli.clone(),
    }
}

/// The install kind of a candidate the Windows probe found.
#[must_use]
pub fn classify(runtime: &str, cand: &Candidate) -> InstallKind {
    let name = program_of(runtime).unwrap_or(runtime);
    if cand.real.is_empty() {
        return InstallKind::Refused(format!(
            "GOAT could not resolve where {} really lives, so it cannot tell how {name} was installed.",
            cand.command
        ));
    }
    if runtime == OPENCODEX {
        // OpenCodex Desktop's MSI puts its `ocx.exe` beside `opencodex-desktop.exe`; that
        // installation updates headlessly with `ocx update --desktop` (OpenCodex 2.100.4+).
        if cand.desktop_cli.is_some() {
            return InstallKind::OpenCodexDesktop;
        }
        return InstallKind::Refused(OPENCODEX_WINDOWS.into());
    }
    // A manager's own layout wins over an npm-shaped one inside it (a pnpm or Volta tree).
    if let Some(reason) = managed_elsewhere(name, &cand.command, &cand.real) {
        return InstallKind::Refused(reason);
    }
    if let Some(package) = npm_package(runtime)
        && let Some(npm) = cand.npm.as_ref()
    {
        return npm_kind(name, cand, npm, package);
    }
    let norm = normalized(&cand.real);
    if norm.contains("/node_modules/") {
        return InstallKind::Refused(format!(
            "{name} at {} belongs to a node_modules folder GOAT cannot prove is a global npm install.",
            cand.command
        ));
    }
    match runtime {
        // Claude Code's native Windows installer keeps claude.exe in %USERPROFILE%\.local\bin and
        // updates it in place (ClaudeMaintenance.ts:28-41: the native install runs `claude update`).
        "claude" if norm.ends_with("/.local/bin/claude.exe") => InstallKind::native(&["update"]),
        // Cursor's Windows installer keeps the agent in %LOCALAPPDATA%\cursor-agent behind .cmd
        // launchers, which GOAT does not start (no shell); the agent updates itself there.
        "cursor" if norm.contains("/cursor-agent/") => InstallKind::Refused(format!(
            "Cursor Agent at {} updates itself on Windows: run agent update on that machine.",
            cand.command
        )),
        _ => InstallKind::Refused(format!(
            "GOAT cannot tell how {name} at {} was installed, so it will not update it.",
            cand.command
        )),
    }
}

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

/// Every file on `path` Windows would start for `program`, in PATH order: per absolute folder the
/// first PATHEXT hit (lower- or upper-case extension, as a case-sensitive folder may hold either).
#[must_use]
pub fn path_hits(program: &str, path: &OsStr, extensions: &[String]) -> Vec<PathBuf> {
    let mut hits = Vec::new();
    for dir in goat2_engine_api::path_env::split_paths(path) {
        if !dir.is_absolute() {
            continue;
        }
        let hit = extensions.iter().find_map(|ext| {
            [ext.clone(), ext.to_ascii_uppercase()]
                .into_iter()
                .map(|e| dir.join(format!("{program}.{e}")))
                .find(|p| p.is_file())
        });
        if let Some(hit) = hit
            && !hits.contains(&hit)
        {
            hits.push(hit);
        }
    }
    hits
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
        if !SHIM_EXTENSIONS.contains(&extension_of(command).as_str())
            || !shim_starts(command, package)
        {
            return None;
        }
        command.parent()?.to_path_buf()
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
/// npm beside each node.exe on PATH. Each is (node.exe, npm-cli.js).
#[must_use]
pub fn npm_candidates(
    prefix: &Path,
    path: &OsStr,
    extensions: &[String],
) -> Vec<(PathBuf, PathBuf)> {
    let nodes = path_hits("node", path, extensions)
        .into_iter()
        .filter(|n| matches!(extension_of(n).as_str(), "exe" | "com"))
        .collect::<Vec<_>>();
    let cli_in = |root: &Path| {
        let cli = root
            .join("node_modules")
            .join("npm")
            .join("bin")
            .join("npm-cli.js");
        cli.is_file().then_some(cli)
    };
    let mut out = Vec::new();
    if let (Some(node), Some(cli)) = (nodes.first(), cli_in(prefix)) {
        out.push((node.clone(), cli));
    }
    for node in &nodes {
        if let Some(cli) = node.parent().and_then(cli_in)
            && !out.iter().any(|(_, c)| *c == cli)
        {
            out.push((node.clone(), cli));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Running native programs
// ---------------------------------------------------------------------------------------------

/// A Windows child GOAT starts: no console window (the host runs without one), no stdin.
pub fn native_command(program: &Path) -> Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut cmd = Command::new(program);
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
        goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// First non-empty line of `<exe> --version` (an exe or com only), else empty.
pub async fn native_version(command: &Path, path: &OsStr) -> String {
    if !matches!(extension_of(command).as_str(), "exe" | "com") {
        return String::new();
    }
    read_output(command, &[OsStr::new("--version")], path)
        .await
        .and_then(|out| {
            out.lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(|l| l.replace('\t', " "))
        })
        .unwrap_or_default()
}

/// The npm facts of a prefix: the first npm (of [npm_candidates]) whose `prefix -g` is the prefix;
/// else the last answer seen, so the refusal can say what npm reported.
async fn npm_facts(prefix: &Path, path: &OsStr, extensions: &[String]) -> NpmFacts {
    let mut facts = NpmFacts {
        prefix: prefix.to_string_lossy().into_owned(),
        npm_present: false,
        reported_prefix: String::new(),
        node: None,
        npm_cli: None,
        path_npm: None,
        writable: false,
    };
    for (node, cli) in npm_candidates(prefix, path, extensions) {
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
        let matched = normalized(&reported) == normalized(&facts.prefix);
        facts.reported_prefix = reported;
        if matched {
            break;
        }
    }
    facts
}

/// `path` with `first` in front (npm runs node for package scripts, so its node comes first).
fn with_first(first: Option<&Path>, path: &OsStr) -> OsString {
    let mut dirs: Vec<PathBuf> = first.map(Path::to_path_buf).into_iter().collect();
    dirs.extend(goat2_engine_api::path_env::split_paths(path));
    std::env::join_paths(dirs).unwrap_or_else(|_| path.to_os_string())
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
    if let Some(package) = npm_package(runtime)
        && let Some(prefix) = npm_prefix_of(command, &real, package)
    {
        cand.version_text = package_version(&prefix, package).unwrap_or_default();
        cand.npm = Some(npm_facts(&prefix, path, extensions).await);
        return cand;
    }
    cand.version_text = native_version(command, path).await;
    cand
}

/// Everything the Windows probe finds for this machine: per runtime the binary the provider probe
/// recorded and the PATH's hits, under `path` (the recorded login PATH, else the host's own).
pub async fn probe(
    path: &OsStr,
    pathext: Option<&OsStr>,
    record: Option<RuntimeLocations>,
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
            facts
                .candidates
                .push(candidate(runtime, Source::Provider, &file, path, &extensions).await);
        }
    }
    for (runtime, _) in RUNTIME_PROGRAMS {
        let hits = program_aliases(runtime)
            .iter()
            .map(|program| path_hits(program, path, &extensions))
            .find(|hits| !hits.is_empty())
            .unwrap_or_default();
        let Some((first, rest)) = hits.split_first() else {
            continue;
        };
        facts
            .candidates
            .push(candidate(runtime, Source::Path, first, path, &extensions).await);
        for other in rest {
            facts.also.push((
                (*runtime).to_owned(),
                other.to_string_lossy().into_owned(),
                real_path(other),
            ));
        }
    }
    facts
}

// ---------------------------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------------------------

/// A native program an update starts, with the PATH it runs under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeUpdate {
    pub label: String,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub path: OsString,
    /// Variables set for this child only.
    pub env: Vec<(OsString, OsString)>,
    /// Variables removed for this child only.
    pub env_remove: Vec<&'static str>,
}

impl NativeUpdate {
    /// The command to spawn (no window, no stdin, output captured).
    #[must_use]
    pub fn command(&self) -> Command {
        let mut cmd = native_command(&self.program);
        cmd.args(&self.args).env("PATH", &self.path);
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        for key in &self.env_remove {
            cmd.env_remove(key);
        }
        cmd
    }
}

/// The native command updating `install` to `version` under `login_path`; Err with the reason
/// for an install GOAT does not update.
pub fn update_command(
    install: &RuntimeInstall,
    login_path: &str,
    version: &str,
) -> Result<NativeUpdate, String> {
    if let Some(why) = install.refusal() {
        return Err(why);
    }
    let name = program_of(&install.runtime).unwrap_or(&install.runtime);
    match &install.kind {
        InstallKind::WindowsNpm {
            prefix,
            package,
            node,
            npm_cli,
        } => {
            let spec = format!("{package}@{version}");
            let node = PathBuf::from(node);
            Ok(NativeUpdate {
                label: format!("npm install -g {spec} (the npm of {prefix})"),
                path: with_first(node.parent(), OsStr::new(login_path)),
                program: node,
                args: [
                    npm_cli.as_str(),
                    "install",
                    "-g",
                    "--prefix",
                    prefix.as_str(),
                    &format!("--allow-scripts={package}"),
                    &spec,
                ]
                .into_iter()
                .map(OsString::from)
                .collect(),
                env: Vec::new(),
                env_remove: Vec::new(),
            })
        }
        InstallKind::SelfUpdating { args, .. } => Ok(NativeUpdate {
            label: format!("{name} {}", args.join(" ")),
            program: PathBuf::from(&install.command),
            args: args.iter().map(OsString::from).collect(),
            path: OsString::from(login_path),
            env: Vec::new(),
            env_remove: Vec::new(),
        }),
        InstallKind::OpenCodexDesktopHeadless => Ok(desktop_headless(install, login_path, false)),
        kind => Err(kind
            .refusal()
            .unwrap_or("GOAT does not update this install on Windows.")
            .to_owned()),
    }
}

/// `ocx.exe update --desktop [--check] --json` for a Windows OpenCodex Desktop install's own
/// `ocx.exe` (OpenCodex src/desktop-update/cli.ts), started natively.
#[must_use]
pub fn desktop_headless(install: &RuntimeInstall, login_path: &str, check: bool) -> NativeUpdate {
    let mut args = vec![OsString::from("update"), OsString::from("--desktop")];
    if check {
        args.push(OsString::from("--check"));
    }
    args.push(OsString::from("--json"));
    NativeUpdate {
        label: "ocx update --desktop --json (OpenCodex Desktop)".to_owned(),
        program: PathBuf::from(&install.command),
        args,
        path: OsString::from(login_path),
        env: Vec::new(),
        env_remove: Vec::new(),
    }
}

/// Windows twin of [super::runtime_install::claude_direct_retry]: `claude.exe update` again with
/// `CLAUDE_CONFIG_DIR` set to `config_dir` (a fresh temporary folder the caller owns and removes)
/// and no proxy variables (#4748).
#[must_use]
pub fn claude_direct_retry(
    install: &RuntimeInstall,
    login_path: &str,
    config_dir: &Path,
) -> Option<NativeUpdate> {
    if install.runtime != "claude" || !matches!(install.kind, InstallKind::SelfUpdating { .. }) {
        return None;
    }
    Some(NativeUpdate {
        label: "claude update (again, without the proxy in its settings)".to_owned(),
        program: PathBuf::from(&install.command),
        args: vec![OsString::from("update")],
        path: OsString::from(login_path),
        env: vec![(
            OsString::from("CLAUDE_CONFIG_DIR"),
            config_dir.as_os_str().to_owned(),
        )],
        env_remove: vec![
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "https_proxy",
            "http_proxy",
            "all_proxy",
        ],
    })
}

/// `install`'s version now: its package's `package.json` for an npm install, else `--version`.
pub async fn current_version(install: &RuntimeInstall, login_path: &str) -> Result<String, String> {
    let text = match &install.kind {
        InstallKind::WindowsNpm {
            prefix, package, ..
        } => package_version(Path::new(prefix), package).unwrap_or_default(),
        _ => native_version(Path::new(&install.command), OsStr::new(login_path)).await,
    };
    if text.is_empty() {
        Err("it printed no version".to_owned())
    } else {
        Ok(text)
    }
}

#[cfg(test)]
#[path = "runtime_install_windows_tests.rs"]
mod tests;
