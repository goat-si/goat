//! Runtime install kinds through the live backend (fixture layouts, loopback feeds) and the
//! coordinator's honesty about what an apply did.

#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
use std::sync::Arc;

use super::test_support::*;
use super::*;
#[cfg(unix)]
use crate::service::runtime_install::{
    DESKTOP_MANAGED, OPENCODEX_DESKTOP, RECORD_FILE, RuntimeLocations, write_record,
};

#[cfg(unix)]
#[path = "fleet_updater_fence_tests.rs"]
mod fence_tests;

#[cfg(unix)]
fn exe(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Copied by a separate process so no sibling test's fork holds it open for writing (ETXTBSY).
    let src = path.with_extension("src");
    std::fs::write(&src, body).unwrap();
    assert!(
        Command::new("cp")
            .arg(&src)
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn link(target: &Path, path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, path).unwrap();
}

/// What a fake runtime does on `update`.
#[cfg(unix)]
#[derive(Clone, Copy)]
enum OnUpdate {
    /// Moves to the new version.
    Bump(&'static str),
    /// Waits until the file exists (at most 30 s), then moves to the new version.
    BumpAfter(&'static str, &'static Path),
    /// Exits 0 and stays on its version.
    Nothing,
    /// What OpenCodex 2.100.14 does for an npm install asked `update --yes --json`: a refusal
    /// on stdout, nothing on stderr, exit 10.
    RefuseOnStdout,
    /// The pinned-update contract's other outcomes: exit code and result JSON (OpenCodex
    /// `update.orchestrated/1`, `ocx.update.result/1`), plus a stderr line.
    Outcome(i32, &'static str, &'static str),
}

#[cfg(unix)]
struct Machine {
    _dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    log: PathBuf,
}

#[cfg(unix)]
impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (home, data, log) = (root.join("home"), root.join("data"), root.join("log"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(&log, "").unwrap();
        Self {
            _dir: dir,
            root,
            home,
            data,
            log,
        }
    }

    /// A fake runtime at `path` on `version` (its state file beside it).
    fn runtime(&self, path: &Path, label: &str, version: &str, on_update: OnUpdate) {
        let state = path.with_extension("version");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&state, format!("{version}\n")).unwrap();
        let update = match on_update {
            OnUpdate::Bump(to) => format!("printf '%s\\n' '{to}' > '{}'", state.display()),
            OnUpdate::BumpAfter(to, gate) => format!(
                "i=0; while [ ! -e '{}' ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done\n\
                 printf '%s\\n' '{to}' > '{}'",
                gate.display(),
                state.display()
            ),
            OnUpdate::Nothing => "exit 0".to_owned(),
            OnUpdate::RefuseOnStdout => "echo '{\"schema\":\"ocx.update.result/1\",\"applied\":false,\"error\":\"plan-unavailable\"}'; exit 10".to_owned(),
            OnUpdate::Outcome(code, json, stderr) => {
                format!("printf '%s\\n' '{json}'; printf '%s\\n' '{stderr}' >&2; exit {code}")
            }
        };
        exe(
            path,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then cat '{}'; exit 0; fi\n\
                 if [ \"$1\" = link ] || [ \"$1\" = status ]; then cat '{}' 2>/dev/null || exit 1; exit 0; fi\n\
                 if [ \"$1 $2\" = \"update --plan\" ]; then cat '{}' 2>/dev/null || echo '{{\"canApply\":true,\"updateInFlight\":false,\"planToken\":\"tok_0123456789abcdef\"}}'; exit 0; fi\n\
                 echo \"{label} $*\" >> '{}'\n[ \"$1\" = update ] || exit 1\n{update}\n",
                state.display(),
                path.with_extension("role").display(),
                path.with_extension("plan").display(),
                self.log.display()
            ),
        );
    }

    /// What the fake OpenCodex at `path` answers to `ocx update --plan --json` (no file: can apply).
    fn plan(&self, path: &Path, json: &str) {
        std::fs::write(path.with_extension("plan"), json).unwrap();
    }

    /// What the fake OpenCodex at `path` answers to `ocx link status --json` (no file: it fails).
    fn role(&self, path: &Path, json: Option<&str>) {
        let file = path.with_extension("role");
        match json {
            Some(json) => std::fs::write(file, json).unwrap(),
            None => {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    /// OpenCodex installed with `bun add -g` (~/.bun/bin/ocx into bun's global node_modules).
    fn bun_ocx(&self, version: &str, on_update: OnUpdate) -> (PathBuf, PathBuf) {
        let entry = self
            .home
            .join(".bun/install/global/node_modules/@bitkyc08/opencodex/bin/ocx.mjs");
        self.runtime(&entry, "bun-ocx", version, on_update);
        link(&entry, &self.home.join(".bun/bin/ocx"));
        (self.home.join(".bun/bin"), entry)
    }

    /// An npm global prefix with `ocx` from `@bitkyc08/opencodex` and its own npm, whose registry
    /// says `newest` is the package's latest release.
    fn npm_ocx(&self, version: &str, on_update: OnUpdate, newest: &str) -> PathBuf {
        let prefix = self.root.join("node");
        let package = prefix.join("lib/node_modules/@bitkyc08/opencodex");
        self.runtime(&package.join("bin/ocx.mjs"), "npm-ocx", version, on_update);
        std::fs::write(package.join("package.json"), "{}").unwrap();
        link(&package.join("bin/ocx.mjs"), &prefix.join("bin/ocx"));
        exe(
            &prefix.join("bin/npm"),
            &format!(
                "#!/bin/sh\n[ \"$1 $2\" = \"prefix -g\" ] && echo '{}'\n\
                 [ \"$1 $2 $3\" = \"view @bitkyc08/opencodex@latest version\" ] && echo '{newest}'\n\
                 exit 0\n",
                prefix.display()
            ),
        );
        prefix.join("bin")
    }

    fn desktop(&self, version: &str) -> PathBuf {
        let cli = self.root.join("OpenCodex/ocx-cli");
        self.runtime(&cli, "desktop-cli", version, OnUpdate::Nothing);
        let shim = self.home.join(".opencodex-desktop/bin/ocx");
        exe(
            &shim,
            &format!(
                "#!/bin/sh\n# OpenCodex Desktop ocx shim v1\n_ocx_cli='{}'\nexec \"$_ocx_cli\" \"$@\"\n",
                cli.display()
            ),
        );
        shim.parent().unwrap().to_path_buf()
    }

    /// One npm global prefix (its own npm) holding codex and opencode. Its npm logs each install,
    /// says OVERLAP when another install still runs in the prefix, holds the prefix a second, then
    /// puts the package on the requested version (or on the one \`lands-on\` names).
    fn npm_prefix(&self, codex: &str, opencode: &str) -> PathBuf {
        let prefix = self.root.join("npm-global");
        for (package, bin, version) in [
            ("@openai/codex", "codex", codex),
            ("opencode-ai", "opencode", opencode),
        ] {
            let dir = prefix.join("lib/node_modules").join(package);
            let entry = dir.join("bin").join(format!("{bin}.js"));
            self.runtime(&entry, bin, version, OnUpdate::Nothing);
            std::fs::write(
                dir.join("package.json"),
                format!("{{\"name\":\"{package}\",\"version\":\"{version}\"}}"),
            )
            .unwrap();
            link(&entry, &prefix.join("bin").join(bin));
        }
        let p = prefix.display();
        exe(
            &prefix.join("bin/npm"),
            &format!(
                "#!/bin/sh\nif [ \"$1 $2\" = \"prefix -g\" ]; then echo '{p}'; exit 0; fi\n\
                 [ \"$1\" = install ] || exit 0\n\
                 echo \"npm $*\" >> '{log}'\n\
                 mkdir '{p}/.busy' 2>/dev/null || echo OVERLAP >> '{log}'\n\
                 sleep 1\n\
                 rm -rf '{p}/.busy'\n\
                 for a in \"$@\"; do spec=$a; done\n\
                 package=${{spec%@*}}; version=${{spec##*@}}\n\
                 [ -f '{p}/lands-on' ] && version=$(cat '{p}/lands-on')\n\
                 for f in '{p}'/lib/node_modules/$package/bin/*.version; do printf '%s\\n' \"$version\" > \"$f\"; done\n",
                log = self.log.display()
            ),
        );
        prefix
    }

    /// A runtime at \`path\` whose \`--version\` first prints \`stderr\` on stderr, then runs \`real\`
    /// (a [Machine::runtime]) and exits with \`code\` (\`real\`'s when None).
    fn noisy(&self, path: &Path, real: &Path, stderr: &str, code: Option<i32>) {
        let tail = code.map_or_else(String::new, |c| format!("exit {c}\n"));
        exe(
            path,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{stderr}' >&2; '{}' --version; {tail}exit $?; fi\nexec '{}' \"$@\"\n",
                real.display(),
                real.display()
            ),
        );
    }

    fn record(&self, dirs: &[&Path]) {
        let mut path: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        path.push(
            crate::service::runtime_install::tests::fixture_tools(&self.root)
                .display()
                .to_string(),
        );
        write_record(
            &self.data,
            &RuntimeLocations {
                login_path: path.join(":"),
                binaries: vec![],
            },
        )
        .unwrap();
        assert!(self.data.join(RECORD_FILE).exists());
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap()
    }

    /// Logged runs other than the read-only reads (`ocx link status --json`, and the headless
    /// Desktop check `ocx update --desktop --check --json`).
    fn changes(&self) -> String {
        self.log()
            .lines()
            .filter(|l| !l.ends_with("status --json") && !l.ends_with("--desktop --check --json"))
            .map(|l| format!("{l}\n"))
            .collect()
    }
}

#[cfg(unix)]
const AGY_MANIFEST: &str = r#"{"version":"1.5.24","url":"https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.24-1/linux-x64/cli_linux_x64.tar.gz","sha512":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;

/// Loopback feeds: OpenCodex 2.100.14 and agy 1.5.24 on every platform.
#[cfg(unix)]
async fn feeds() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
                let body = if path == "/ocx/latest.json" {
                    r#"{"version":"2.100.14"}"#
                } else if path.starts_with("/agy/") {
                    AGY_MANIFEST
                } else if path == "/npm/@anthropic-ai%2fclaude-code/latest" {
                    r#"{"version":"2.0.1"}"#
                } else if path == "/npm/@openai%2fcodex/latest" {
                    r#"{"version":"0.174.0"}"#
                } else if path == "/npm/opencode-ai/latest" {
                    r#"{"version":"1.0.200"}"#
                } else if path == "/cursor/install" {
                    "DOWNLOAD_URL=\"https://downloads.cursor.com/lab/2026.12.05-aaaaaaa/${OS}/${ARCH}/agent-cli-package.tar.gz\"\n"
                } else {
                    ""
                };
                let status = if body.is_empty() {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

#[cfg(unix)]
async fn backend(m: &Machine) -> LiveFleetBackend {
    let base = feeds().await;
    LiveFleetBackend::new("This machine", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_npm_registry_base_url(format!("{base}/npm"))
        .with_opencodex_latest_url(format!("{base}/ocx/latest.json"))
        .with_agy_manifest_base_url(format!("{base}/agy"))
        .with_cursor_install_url(format!("{base}/cursor/install"))
        .with_data_dir(Some(m.data.clone()))
        .with_runtime_home(m.home.clone())
        .with_runtime_app_dirs(vec![m.root.join("Applications")])
        .without_updater_fence()
}

#[cfg(unix)]
fn local() -> FleetTarget {
    mk_target("local", "local", "This machine", true, &[])
}

#[cfg(unix)]
async fn rows(live: &LiveFleetBackend) -> Vec<FleetRuntimeUpdateEntry> {
    let target = local();
    live.probe_runtimes(&target)
        .await
        .unwrap()
        .into_iter()
        .map(|snap| build_runtime_entry(&target, snap))
        .collect()
}

#[cfg(unix)]
fn entry<'a>(rows: &'a [FleetRuntimeUpdateEntry], runtime: &str) -> &'a FleetRuntimeUpdateEntry {
    rows.iter()
        .find(|r| r.runtime == runtime)
        .unwrap_or_else(|| panic!("no {runtime} row in {rows:#?}"))
}

/// This machine on Windows (its rules run here with fake binaries; Windows starts them by
/// PATHEXT): PC1's npm Codex is checked and updated through the npm that owns its prefix
/// (node.exe running npm-cli.js, no shell), and Claude Code's native claude.exe updates itself.
#[cfg(unix)]
#[tokio::test]
async fn this_windows_machine_checks_and_updates_npm_and_native_runtimes_without_a_shell() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (npm_prefix, nodejs, local_bin, data) = (
        root.join("AppData/Roaming/npm"),
        root.join("Program Files/nodejs"),
        root.join(".local/bin"),
        root.join("data"),
    );
    std::fs::create_dir_all(&data).unwrap();
    let log = root.join("log");
    std::fs::write(&log, "").unwrap();
    let pkg = npm_prefix.join("node_modules/@openai/codex/package.json");
    std::fs::create_dir_all(pkg.parent().unwrap()).unwrap();
    std::fs::write(&pkg, r#"{"name":"@openai/codex","version":"0.170.0"}"#).unwrap();
    // npm's cmd-shim (what PC1's %APPDATA%\npm\codex.cmd runs).
    std::fs::write(
        npm_prefix.join("codex.cmd"),
        "@ECHO off\r\nSETLOCAL\r\n\"%_prog%\" \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n",
    )
    .unwrap();
    std::fs::create_dir_all(nodejs.join("node_modules/npm/bin")).unwrap();
    std::fs::write(nodejs.join("node_modules/npm/bin/npm-cli.js"), "").unwrap();
    exe(
        &nodejs.join("node.exe"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"node.exe $*\" >> '{log}'\nshift\ncase \"$1\" in\n  prefix) printf '%s\\n' '{prefix}' ;;\n  install) for a; do spec=$a; done; v=$(printf %s \"$spec\" | sed 's/.*@//'); printf '{{\"name\":\"@openai/codex\",\"version\":\"%s\"}}' \"$v\" > '{pkg}' ;;\nesac\n",
            log = log.display(),
            prefix = npm_prefix.display(),
            pkg = pkg.display(),
        ),
    );
    let claude_version = root.join("claude-version");
    std::fs::write(&claude_version, "2.1.337").unwrap();
    exe(
        &local_bin.join("claude.exe"),
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"claude.exe $*\" >> '{log}'\ncase \"$1\" in\n  --version) printf '%s (Claude Code)\\n' \"$(cat '{v}')\" ;;\n  update) printf 2.1.340 > '{v}' ;;\nesac\n",
            log = log.display(),
            v = claude_version.display(),
        ),
    );
    // Loopback npm registry: Codex 0.174.0, Claude Code 2.1.340.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
                let body = match path.as_str() {
                    "/npm/@openai%2fcodex/latest" => r#"{"version":"0.174.0"}"#,
                    "/npm/@anthropic-ai%2fclaude-code/latest" => r#"{"version":"2.1.340"}"#,
                    _ => "",
                };
                let status = if body.is_empty() {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    // The fakes are sh scripts that use cat and sed.
    let path = std::env::join_paths([
        npm_prefix.as_path(),
        nodejs.as_path(),
        local_bin.as_path(),
        Path::new("/bin"),
        Path::new("/usr/bin"),
    ])
    .unwrap();
    let live = LiveFleetBackend::new("This machine", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None)
        .with_npm_registry_base_url(format!("http://{addr}/npm"))
        .with_data_dir(Some(data))
        .with_windows_runtimes(path, Some(".COM;.EXE;.BAT;.CMD".into()))
        .without_updater_fence();
    let target = local();
    let rows: Vec<_> = live
        .probe_runtimes(&target)
        .await
        .unwrap()
        .into_iter()
        .map(|snap| build_runtime_entry(&target, snap))
        .collect();
    let row = |runtime: &str| {
        rows.iter()
            .find(|r| r.runtime == runtime)
            .unwrap_or_else(|| panic!("no {runtime} row in {rows:#?}"))
            .clone()
    };
    let codex = row("codex");
    assert_eq!(
        codex.current_version.as_deref(),
        Some("0.170.0"),
        "{codex:?}"
    );
    assert_eq!(codex.available_version.as_deref(), Some("0.174.0"));
    assert!(codex.selectable && codex.update_available, "{codex:?}");
    let claude = row("claude");
    assert_eq!(
        claude.current_version.as_deref(),
        Some("2.1.337"),
        "{claude:?}"
    );
    assert!(claude.selectable, "{claude:?}");

    let done = live.apply_runtime_update(&target, &codex).await.unwrap();
    assert_eq!(done.status, FleetApplyItemStatus::Updated);
    assert_eq!(done.to_version.as_deref(), Some("0.174.0"));
    let done = live.apply_runtime_update(&target, &claude).await.unwrap();
    assert_eq!(done.to_version.as_deref(), Some("2.1.340"));

    let runs = std::fs::read_to_string(&log).unwrap();
    let cli = nodejs.join("node_modules/npm/bin/npm-cli.js");
    assert!(
        runs.contains(&format!(
            "node.exe {} install -g --prefix {} --include=optional --allow-scripts=@openai/codex @openai/codex@0.174.0",
            cli.display(),
            npm_prefix.display()
        )),
        "{runs}"
    );
    assert!(runs.lines().any(|l| l == "claude.exe update"), "{runs}");
}

/// A Windows machine reached over SSH is never sent POSIX shell commands.
#[tokio::test]
async fn a_windows_machine_over_ssh_is_not_sent_sh() {
    let live = LiveFleetBackend::new("This machine", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None);
    let mut target = mk_target("pc1", "desktop-7ita50e", "PC1", false, &[]);
    target.platform = "windows-x64".into();
    assert_eq!(
        live.probe_runtimes(&target).await.err().as_deref(),
        Some(REMOTE_WINDOWS)
    );
}

/// The owner's Update dialog showed "local update for `opencodex` failed:" with nothing after it:
/// OpenCodex printed its refusal on stdout and GOAT kept only stderr.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_opencodex_update_carries_its_exit_code_and_what_it_printed() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::RefuseOnStdout);
    m.role(&entry_path, Some("{}"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(ocx.selectable && ocx.update_available, "{ocx:?}");
    let err = live.apply_runtime_update(&local(), ocx).await.unwrap_err();
    assert!(err.contains("exited with code 10"), "{err}");
    assert!(err.contains("plan-unavailable"), "{err}");
    assert_eq!(
        m.changes(),
        "bun-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef\n"
    );
}

/// cc-01..03: "agy: command not found". agy lives in ~/.local/bin, on the host's login PATH only.
#[cfg(unix)]
#[tokio::test]
async fn agy_on_the_login_path_only_updates_and_reports_its_new_version() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Bump("1.5.24"));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    assert!(row.selectable, "{row:?}");
    let outcome = live.apply_runtime_update(&local(), row).await.unwrap();
    assert_eq!(outcome.status, FleetApplyItemStatus::Updated);
    assert_eq!(outcome.from_version.as_deref(), Some("1.5.22"));
    assert_eq!(outcome.to_version.as_deref(), Some("1.5.24"));
    assert_eq!(m.log(), "agy update\n");
}

/// "Agy 1.5.24 -> 1.5.24 Updated": an update that changed nothing is never reported as one.
#[cfg(unix)]
#[tokio::test]
async fn an_update_that_leaves_the_version_unchanged_is_not_updated() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Nothing);
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let err = live
        .apply_runtime_update(&local(), entry(&rows, "agy"))
        .await
        .unwrap_err();
    assert!(err.contains("still reports 1.5.22"), "{err}");
}

/// cc-09 "Codex: still on 0.167.2": when the update leaves what runs unchanged, the failure names
/// the other copies on the login PATH, so the shadowing is visible.
#[cfg(unix)]
#[tokio::test]
async fn an_update_that_changed_nothing_names_the_other_copies_on_path() {
    let m = Machine::new();
    let first = m.home.join(".local/bin/agy");
    m.runtime(&first, "agy", "1.5.22", OnUpdate::Nothing);
    let second = m.root.join("other/bin/agy");
    m.runtime(&second, "agy2", "1.5.24", OnUpdate::Nothing);
    m.record(&[first.parent().unwrap(), second.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let err = live
        .apply_runtime_update(&local(), entry(&rows, "agy"))
        .await
        .unwrap_err();
    assert!(err.contains("still reports 1.5.22"), "{err}");
    assert!(err.contains(&second.display().to_string()), "{err}");
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_only_opencodex_is_shown_but_never_offered_or_run() {
    let m = Machine::new();
    let bin = m.desktop("2.100.12");
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(!ocx.selectable, "{ocx:?}");
    assert_eq!(ocx.reason.as_deref(), Some(DESKTOP_MANAGED));
    assert_eq!(ocx.current_version.as_deref(), Some("2.100.12"));
    let err = live.apply_runtime_update(&local(), ocx).await.unwrap_err();
    assert_eq!(err, DESKTOP_MANAGED);
    assert_eq!(m.changes(), "", "the Desktop CLI ran");
}

#[cfg(unix)]
#[tokio::test]
async fn a_cli_and_desktop_opencodex_are_two_rows_and_only_the_cli_one_updates() {
    let m = Machine::new();
    let (cli_bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::Bump("2.100.14"));
    m.role(&entry_path, Some("{\"link\":{\"role\":\"home\"}}"));
    let desktop_bin = m.desktop("2.100.13");
    m.record(&[&cli_bin, &desktop_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let cli = entry(&rows, OPENCODEX_RUNTIME);
    let app = entry(&rows, OPENCODEX_DESKTOP);
    assert!(cli.selectable, "{cli:?}");
    assert!(!app.selectable, "{app:?}");
    assert_eq!(app.reason.as_deref(), Some(DESKTOP_MANAGED));
    assert_eq!(app.current_version.as_deref(), Some("2.100.13"));
    let outcome = live.apply_runtime_update(&local(), cli).await.unwrap();
    assert_eq!(outcome.to_version.as_deref(), Some("2.100.14"));
    assert_eq!(
        m.changes(),
        "bun-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef\n",
        "only the CLI install's own updater ran"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn npm_and_desktop_opencodex_are_two_rows_and_only_the_npm_one_is_offered() {
    let m = Machine::new();
    let npm_bin = m.npm_ocx("2.100.12", OnUpdate::Bump("2.100.14"), "2.100.14");
    m.role(
        &npm_bin.join("../lib/node_modules/@bitkyc08/opencodex/bin/ocx.mjs"),
        Some("{}"),
    );
    let desktop_bin = m.desktop("2.100.13");
    m.record(&[&npm_bin, &desktop_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let cli = entry(&rows, OPENCODEX_RUNTIME);
    let app = entry(&rows, OPENCODEX_DESKTOP);
    assert!(cli.selectable, "{cli:?}");
    assert_eq!(app.reason.as_deref(), Some(DESKTOP_MANAGED));
    assert!(!app.selectable);
    live.apply_runtime_update(&local(), cli).await.unwrap();
    assert_eq!(
        m.changes(),
        "npm-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef\n",
        "the Desktop install ran"
    );
}

fn home_and_children() -> Vec<MockTargetBehavior> {
    home_and_children_rows()
}

/// OpenCodex's pinned update (`update.orchestrated/1`, since 2.97.0) covers npm, pnpm and bun
/// installs through the package's own `ocx` launcher: one command, with the npm prefix first on
/// the recorded login PATH.
#[cfg(unix)]
#[tokio::test]
async fn an_npm_opencodex_updates_with_one_pinned_ocx_command() {
    let m = Machine::new();
    let bin = m.npm_ocx("2.100.12", OnUpdate::Bump("2.100.14"), "2.100.14");
    m.role(
        &bin.join("../lib/node_modules/@bitkyc08/opencodex/bin/ocx.mjs"),
        Some("{\"link\":{\"role\":\"child\"}}"),
    );
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(ocx.selectable, "{ocx:?}");
    assert_eq!(ocx.open_codex_role, Some(OpenCodexRole::Child));
    let outcome = live.apply_runtime_update(&local(), ocx).await.unwrap();
    assert_eq!(outcome.to_version.as_deref(), Some("2.100.14"));
    assert_eq!(
        m.changes(),
        "npm-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef\n"
    );
}

/// An OpenCodex older than 2.97.0 cannot take an exact version: it is updated by hand once.
#[cfg(unix)]
#[tokio::test]
async fn an_opencodex_before_the_pinned_update_is_updated_manually_once() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.96.4", OnUpdate::Bump("2.100.14"));
    m.role(&entry_path, Some("{}"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(!ocx.selectable, "{ocx:?}");
    let why = ocx.reason.as_deref().unwrap_or("");
    assert!(
        why.contains("2.97.0") && why.contains("manually once"),
        "{why}"
    );
    assert!(live.apply_runtime_update(&local(), ocx).await.is_err());
    assert_eq!(m.changes(), "");
}

#[cfg(unix)]
async fn ocx_outcome(on_update: OnUpdate) -> String {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", on_update);
    m.role(&entry_path, Some("{}"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    live.apply_runtime_update(&local(), entry(&rows, OPENCODEX_RUNTIME))
        .await
        .unwrap_err()
}

#[cfg(unix)]
const UNVERIFIED: &str = r#"{"schema":"ocx.update.result/1","applied":false,"fromVersion":"2.100.12","toVersion":"2.100.14","installer":"bun","restarted":false,"healthy":false,"rolledBack":false,"error":"outcome-unverified"}"#;

/// Review R2 P1 (pinned slice): OpenCodex's own install-local state decides whether an update may
/// start (its plan's updateInFlight reads its on-disk update mutex, lease and marker,
/// sync-update-mutex.mjs:228-234). An update OpenCodex reports in flight, for example one that
/// ended unverified (exit 12) or that another controller started, is never started again.
#[cfg(unix)]
#[tokio::test]
async fn an_opencodex_update_in_flight_is_not_started_again() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::Outcome(12, UNVERIFIED, ""));
    m.role(&entry_path, Some("{}"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows1 = rows(&live).await;
    let ocx = entry(&rows1, OPENCODEX_RUNTIME);
    let first = live.apply_runtime_update(&local(), ocx).await.unwrap_err();
    assert!(first.contains("could not verify"), "{first}");
    m.plan(
        &entry_path,
        r#"{"canApply":false,"updateInFlight":true,"reason":"update-in-flight","planToken":"tok_0123456789abcdef"}"#,
    );
    let rows2 = rows(&live).await;
    let err = live
        .apply_runtime_update(&local(), entry(&rows2, OPENCODEX_RUNTIME))
        .await
        .unwrap_err();
    assert!(err.contains("in flight"), "{err}");
    assert_eq!(
        m.changes().lines().count(),
        1,
        "a second update ran: {}",
        m.changes()
    );
}

/// The update is bound to the plan OpenCodex just made (`--expect-plan`), so it refuses itself
/// if the install or its runtime changed in between.
#[cfg(unix)]
#[tokio::test]
async fn the_opencodex_update_is_bound_to_its_plan() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::Bump("2.100.14"));
    m.role(&entry_path, Some("{}"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    live.apply_runtime_update(&local(), entry(&rows, OPENCODEX_RUNTIME))
        .await
        .unwrap();
    assert_eq!(
        m.changes(),
        "bun-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef\n"
    );
}

/// A plan OpenCodex refuses starts nothing and says why.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_opencodex_plan_starts_nothing() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::Bump("2.100.14"));
    m.role(&entry_path, Some("{}"));
    m.plan(
        &entry_path,
        r#"{"canApply":false,"updateInFlight":false,"reason":"runtime-ownership-refused","planToken":"tok_0123456789abcdef"}"#,
    );
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let err = live
        .apply_runtime_update(&local(), entry(&rows, OPENCODEX_RUNTIME))
        .await
        .unwrap_err();
    assert!(err.contains("runtime-ownership-refused"), "{err}");
    assert_eq!(m.changes(), "");
}

/// Exit 11: the update failed and OpenCodex verified the previous version is active again.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_pinned_update_says_the_previous_version_is_active_again() {
    let err = ocx_outcome(OnUpdate::Outcome(
        11,
        r#"{"schema":"ocx.update.result/1","applied":false,"fromVersion":"2.100.12","toVersion":"2.100.14","installer":"bun","restarted":true,"healthy":true,"rolledBack":true,"error":"runtime-unhealthy"}"#,
        "opencodex: update failed (runtime-unhealthy): the new proxy did not answer",
    ))
    .await;
    assert!(err.contains("runtime-unhealthy"), "{err}");
    assert!(err.contains("2.100.12 is active again"), "{err}");
    assert!(err.contains("rolled back"), "{err}");
}

/// Exit 12: unverified or still running; GOAT says so and does not call it failed or updated.
#[cfg(unix)]
#[tokio::test]
async fn an_unverified_pinned_update_is_reported_as_unverified() {
    let err = ocx_outcome(OnUpdate::Outcome(
        12,
        r#"{"schema":"ocx.update.result/1","applied":false,"fromVersion":"2.100.12","toVersion":"2.100.14","installer":"bun","restarted":false,"healthy":false,"rolledBack":false,"error":"outcome-unverified"}"#,
        "",
    ))
    .await;
    assert!(err.contains("outcome-unverified"), "{err}");
    assert!(err.contains("could not verify"), "{err}");
}

/// Review R2 P1: a machine whose OpenCodex role cannot be read may be a Child; it is not offered.
/// One that answers without a role is standalone and is.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_opencodex_role_is_not_offered() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::Bump("2.100.14"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let unknown = rows(&live).await;
    let ocx = entry(&unknown, OPENCODEX_RUNTIME);
    assert!(!ocx.selectable, "{ocx:?}");
    assert!(
        ocx.reason.as_deref().unwrap_or("").contains("role"),
        "{ocx:?}"
    );
    m.role(&entry_path, Some("{\"link\":null}"));
    let standalone = rows(&live).await;
    let ocx = entry(&standalone, OPENCODEX_RUNTIME);
    assert!(ocx.selectable, "{ocx:?}");
    assert_eq!(ocx.open_codex_role, None);
}

/// Review R2 P1: apply reads the role again and refuses when it is no longer the checked one.
#[cfg(unix)]
#[tokio::test]
async fn an_opencodex_whose_role_changed_since_the_check_is_not_updated() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::Bump("2.100.14"));
    m.role(&entry_path, Some("{\"link\":{\"role\":\"home\"}}"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert_eq!(ocx.open_codex_role, Some(OpenCodexRole::Home));
    m.role(&entry_path, Some("{\"link\":{\"role\":\"child\"}}"));
    let err = live.apply_runtime_update(&local(), ocx).await.unwrap_err();
    assert!(err.contains("role"), "{err}");
    m.role(&entry_path, None);
    let err = live.apply_runtime_update(&local(), ocx).await.unwrap_err();
    assert!(err.contains("role"), "{err}");
    assert_eq!(m.changes(), "");
}

/// A bun install goes to exactly the offered version through ocx's orchestrated update.
#[cfg(unix)]
#[tokio::test]
async fn a_bun_opencodex_updates_pinned_to_the_offered_version() {
    let m = Machine::new();
    let (bin, entry_path) = m.bun_ocx("2.100.12", OnUpdate::Bump("2.100.14"));
    m.role(&entry_path, Some("{\"link\":{\"role\":\"home\"}}"));
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let outcome = live
        .apply_runtime_update(&local(), entry(&rows, OPENCODEX_RUNTIME))
        .await
        .unwrap();
    assert_eq!(outcome.to_version.as_deref(), Some("2.100.14"));
    assert_eq!(
        m.changes(),
        "bun-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef\n"
    );
}

/// Review R2 P1: a role read is a role, a confirmed standalone machine, or unknown.
#[test]
fn opencodex_role_reads_tell_standalone_from_unknown() {
    assert_eq!(
        read_opencodex_role(true, "{\"link\":{\"role\":\"child\"}}"),
        RoleRead::Role(OpenCodexRole::Child)
    );
    assert_eq!(
        read_opencodex_role(true, "{\"link\":null}"),
        RoleRead::Standalone
    );
    assert_eq!(read_opencodex_role(true, "{}"), RoleRead::Standalone);
    assert!(matches!(
        read_opencodex_role(false, "{}"),
        RoleRead::Unknown(_)
    ));
    assert!(matches!(
        read_opencodex_role(true, "not json"),
        RoleRead::Unknown(_)
    ));
    assert!(matches!(
        read_opencodex_role(true, "{\"role\":\"mirror\"}"),
        RoleRead::Unknown(_)
    ));
}

/// Review R1 P1: the update runs only against the install that was checked; another install at
/// the same version that took its place is refused.
#[cfg(unix)]
#[tokio::test]
async fn an_install_that_changed_since_the_check_is_not_updated() {
    let m = Machine::new();
    let checked = m.home.join(".local/bin/agy");
    m.runtime(&checked, "checked-agy", "1.5.22", OnUpdate::Bump("1.5.24"));
    m.record(&[checked.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let other = m.root.join("other/.local/bin/agy");
    m.runtime(&other, "other-agy", "1.5.22", OnUpdate::Bump("1.5.24"));
    m.record(&[other.parent().unwrap(), checked.parent().unwrap()]);
    let err = live
        .apply_runtime_update(&local(), entry(&rows, "agy"))
        .await
        .unwrap_err();
    assert!(err.contains("not the install that was checked"), "{err}");
    assert_eq!(m.changes(), "");
}

/// Review R1 P1: an installer is never killed; one that outlives the wait is reported as still
/// running, and no second update of that install starts until it ends.
#[cfg(unix)]
#[tokio::test]
async fn a_slow_update_is_left_running_and_blocks_a_second_one() {
    let m = Machine::new();
    let gate: &'static Path = Box::leak(m.root.join("let-it-finish").into_boxed_path());
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::BumpAfter("1.5.24", gate));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m)
        .await
        .with_update_wait(Duration::from_millis(500));
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    let first = live.apply_runtime_update(&local(), row).await.unwrap_err();
    assert!(first.contains("still running"), "{first}");
    let second = live.apply_runtime_update(&local(), row).await.unwrap_err();
    assert!(second.contains("still running"), "{second}");
    assert!(!live.close_installs(), "GOAT must not stop under it");
    std::fs::write(gate, "").unwrap();
    // Bounded: the installer ends within its own 30 s loop once the gate exists.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::fs::read_to_string(agy.with_extension("version")).unwrap() != "1.5.24\n" {
        assert!(
            std::time::Instant::now() < deadline,
            "the installer never finished"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        m.changes(),
        "agy update\n",
        "the installer ran once and was not killed"
    );
    // Its command ends a moment after its last write.
    while !live.close_installs() {
        // discipline-allow: test-wall-clock bounds the poll at the deadline above, no timing is asserted
        assert!(std::time::Instant::now() < deadline, "still installing");
        // discipline-allow: test-fixed-sleep bounded poll of in-process state, no child output read
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let wait = Duration::from_secs(10);
    let here = local();
    let again = live
        .run_update_script(&here, "agy", "true", wait, None)
        .await;
    let closed = again.err().unwrap();
    assert!(closed.contains("stopping for its own update"), "{closed}");
}

/// Read-only live dry run (owner evidence, never in CI). With `GOAT2_RUNTIME_DRY_RUN_SCRIPT` set it
/// prints the remote probe script; with `GOAT2_RUNTIME_DRY_RUN_OUTPUTS` (comma-separated files of
/// that script's output, run on fleet machines) it prints each machine's installs and rows; with
/// `GOAT2_RUNTIME_DRY_RUN_HOSTS` (SSH aliases) it probes them over the real SSH path. It runs the
/// probe script, the OpenCodex role read and the version feeds only; no update.
#[tokio::test]
#[ignore = "live fleet machines; run by hand"]
async fn live_dry_run_prints_detected_install_kinds() {
    if std::env::var_os("GOAT2_RUNTIME_DRY_RUN_SCRIPT").is_some() {
        println!(
            "{}",
            crate::service::runtime_install::probe_script(None, false, None)
        );
    }
    let live_feeds = LiveFleetBackend::new("dry run", "0.0.0", None, Arc::new(Vec::new));
    let outputs = std::env::var("GOAT2_RUNTIME_DRY_RUN_OUTPUTS").unwrap_or_default();
    for file in outputs.split(',').map(str::trim).filter(|f| !f.is_empty()) {
        let facts =
            crate::service::runtime_install::parse_probe(&std::fs::read_to_string(file).unwrap());
        println!("== {file}\nrecorded login PATH: {}", facts.record.is_some());
        for install in crate::service::runtime_install::installs(&facts) {
            let current = extract_version_token(&install.version_text)
                .filter(|_| !install.version_text.is_empty());
            let latest = live_feeds
                .fetch_latest_runtime_version(&install.runtime, facts.platform)
                .await;
            let row = install_snapshot(
                &install,
                current,
                latest,
                facts.record.is_some(),
                &RoleRead::Standalone,
            );
            println!(
                "{} {} ({:?})\n    kind {:?}\n    row {:?} -> {:?} selectable={} reason={:?}",
                install.row,
                install.command,
                install.version_text,
                install.kind,
                row.current_version,
                row.available_version,
                row.selectable,
                row.reason
            );
        }
    }
    let hosts = std::env::var("GOAT2_RUNTIME_DRY_RUN_HOSTS").unwrap_or_default();
    let live = LiveFleetBackend::new("dry run", "0.0.0", None, Arc::new(Vec::new))
        .with_ssh_config_path(None);
    for host in hosts.split(',').map(str::trim).filter(|h| !h.is_empty()) {
        let target = mk_target(host, host, host, false, &[]);
        println!("== {host}");
        match live.runtime_facts(&target).await {
            Ok((facts, login_path)) => {
                println!(
                    "recorded login PATH: {}",
                    if login_path.is_some() { "yes" } else { "no" }
                );
                for install in crate::service::runtime_install::installs(&facts) {
                    println!(
                        "install {} {} version {:?} kind {:?}",
                        install.row, install.command, install.version_text, install.kind
                    );
                }
            }
            Err(err) => println!("probe failed: {err}"),
        }
        match live.probe_runtimes(&target).await {
            Ok(rows) => {
                for row in rows {
                    println!(
                        "row {} {:?} -> {:?} selectable={} reason={:?}",
                        row.runtime,
                        row.current_version,
                        row.available_version,
                        row.selectable,
                        row.reason
                    );
                }
            }
            Err(err) => println!("rows failed: {err}"),
        }
    }
}

/// Row precedence: an equal version is up to date (the dialog hides it); otherwise an install
/// GOAT does not update says who does; a remote machine without a recorded login PATH offers
/// nothing; only then the feed.
#[test]
fn a_row_is_offered_only_with_a_channel_a_login_path_and_a_newer_version() {
    use crate::service::runtime_install::{InstallKind, RuntimeInstall};
    let install = |kind| RuntimeInstall {
        row: "agy".into(),
        runtime: "agy".into(),
        command: "/home/u/.local/bin/agy".into(),
        real: "/home/u/.local/bin/agy".into(),
        version_text: "1.5.22".into(),
        empty_version_exit_zero: false,
        kind,
        shadowed: Vec::new(),
        first_on_path: true,
    };
    let native = install(InstallKind::native(&["update"]));
    let refused = install(InstallKind::Refused(
        "agy is not installed as a CLI here.".into(),
    ));
    let snap = |i: &RuntimeInstall, current: &str, path: bool| {
        install_snapshot(
            i,
            Some(current.into()),
            Ok("1.5.24".into()),
            path,
            &RoleRead::Standalone,
        )
    };
    let same = snap(&refused, "1.5.24", false);
    assert_eq!(
        (same.selectable, same.reason.as_deref()),
        (false, Some("up_to_date"))
    );
    let refusal = snap(&refused, "1.5.22", true);
    assert_eq!(
        refusal.reason.as_deref(),
        Some("agy is not installed as a CLI here.")
    );
    let no_path = snap(&native, "1.5.22", false);
    assert!(!no_path.selectable);
    assert!(no_path.reason.unwrap().contains("login-shell PATH"));
    let offered = snap(&native, "1.5.22", true);
    assert!(
        offered.selectable && offered.reason.is_none(),
        "{offered:?}"
    );
    let unknown = install_snapshot(
        &native,
        None,
        Ok("1.5.24".into()),
        true,
        &RoleRead::Standalone,
    );
    assert!(!unknown.selectable && unknown.reason.unwrap().contains("could not read"));
}

fn home_and_children_rows() -> Vec<MockTargetBehavior> {
    let ocx = |role| RuntimeProbeSnapshot {
        runtime: OPENCODEX_RUNTIME.to_string(),
        kind: FleetRuntimeKind::Opencodex,
        open_codex_role: Some(role),
        current_version: Some("2.100.12".into()),
        available_version: Some("2.100.14".into()),
        selectable: true,
        reason: None,
        migrate_from: None,
    };
    [
        ("home-box", OpenCodexRole::Home),
        ("child-a", OpenCodexRole::Child),
    ]
    .into_iter()
    .map(|(id, role)| MockTargetBehavior {
        target: mk_target(id, id, id, id == "home-box", &[]),
        servers: Ok(vec![]),
        runtimes: Ok(vec![ocx(role)]),
        probe_delay: None,
        hang_probe: false,
    })
    .collect()
}

/// cc-02: "skipped OpenCodex Child update because Home failed" with no reason after it.
#[tokio::test]
async fn a_home_failure_without_a_message_still_tells_its_children_why() {
    let backend = Arc::new(MockFleetBackend::new(home_and_children()));
    backend.set_runtime_outcome("home-box:opencodex", Err(String::new()));
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let result = updater
        .apply(
            vec![],
            vec!["home-box:opencodex".into(), "child-a:opencodex".into()],
        )
        .await;
    let home = result
        .runtimes
        .iter()
        .find(|r| r.id == "home-box:opencodex")
        .unwrap();
    let home_error = home.error.as_deref().unwrap_or("");
    assert!(!home_error.trim().is_empty(), "{home:?}");
    let child = result
        .runtimes
        .iter()
        .find(|r| r.id == "child-a:opencodex")
        .unwrap();
    assert_eq!(child.status, FleetApplyItemStatus::Skipped);
    let why = child.error.as_deref().unwrap_or("");
    assert!(
        why.contains("home-box") && why.contains(home_error),
        "{why}"
    );
}

/// A Home that was skipped (refused, not run) is not up to date: its Children wait.
#[tokio::test]
async fn a_home_that_was_not_updated_holds_its_children() {
    let backend = Arc::new(MockFleetBackend::new(home_and_children()));
    backend.set_runtime_outcome(
        "home-box:opencodex",
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Skipped,
            from_version: Some("2.100.12".into()),
            to_version: None,
        }),
    );
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let result = updater
        .apply(
            vec![],
            vec!["home-box:opencodex".into(), "child-a:opencodex".into()],
        )
        .await;
    let child = result
        .runtimes
        .iter()
        .find(|r| r.id == "child-a:opencodex")
        .unwrap();
    assert_eq!(child.status, FleetApplyItemStatus::Skipped, "{child:?}");
    assert!(
        !backend
            .trace()
            .contains(&"start:child-a:opencodex".to_string())
    );
}

/// A backend that says Updated while the version did not move is recorded as a failure.
#[tokio::test]
async fn an_updated_outcome_on_the_same_version_is_a_failure() {
    let target = mk_target("box", "box", "Box", false, &[]);
    let backend = Arc::new(MockFleetBackend::new(vec![MockTargetBehavior {
        target,
        servers: Ok(vec![]),
        runtimes: Ok(vec![mk_cli("claude", "2.1.336", "2.1.337")]),
        probe_delay: None,
        hang_probe: false,
    }]));
    backend.set_runtime_outcome(
        "box:claude",
        Ok(ApplyStepOutcome {
            status: FleetApplyItemStatus::Updated,
            from_version: Some("2.1.336".into()),
            to_version: Some("2.1.336".into()),
        }),
    );
    let updater = FleetUpdater::new(Arc::clone(&backend) as Arc<dyn FleetBackend>);
    let result = updater.apply(vec![], vec!["box:claude".into()]).await;
    let item = &result.runtimes[0];
    assert_eq!(item.status, FleetApplyItemStatus::Failed, "{item:?}");
    assert!(
        item.error.as_deref().unwrap_or("").contains("2.1.336"),
        "{item:?}"
    );
}

/// A fake OpenCodex Desktop whose own ocx has the headless updater (OpenCodex 2.100.4+ on a
/// Windows MSI install): `update --desktop --check --json` answers `check` with exit `check_code`;
/// `update --desktop --json` moves it to 2.100.14 and reports `updated`.
#[cfg(unix)]
fn headless_desktop(m: &Machine, check: &str, check_code: i32) -> PathBuf {
    headless_desktop_applying(
        m,
        check,
        check_code,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"updated","exitCode":0,"installedVersion":"2.100.12","targetVersion":"2.100.14","message":"done"}"#,
        "opencodex 2.100.14",
    )
}

/// [headless_desktop] whose `update --desktop --json` prints `apply` and leaves `--version`
/// answering `after`; [desktop_check] changes what its check answers.
#[cfg(unix)]
fn headless_desktop_applying(
    m: &Machine,
    check: &str,
    check_code: i32,
    apply: &str,
    after: &str,
) -> PathBuf {
    let cli = m.root.join("OpenCodex/ocx-cli");
    let state = cli.with_extension("version");
    std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
    std::fs::write(&state, "opencodex 2.100.12\n").unwrap();
    std::fs::write(cli.with_extension("role"), "{}").unwrap();
    desktop_check(m, check, check_code);
    exe(
        &cli,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then cat '{state}'; exit 0; fi\n\
             if [ \"$1\" = link ] || [ \"$1\" = status ]; then cat '{role}'; exit 0; fi\n\
             echo \"desktop-cli $*\" >> '{log}'\n\
             if [ \"$*\" = 'update --desktop --check --json' ]; then cat '{check}'; exit \"$(cat '{code}')\"; fi\n\
             if [ \"$*\" = 'update --desktop --json' ]; then echo '{after}' > '{state}'; \
             echo '{apply}'; exit 0; fi\n\
             exit 64\n",
            state = state.display(),
            role = cli.with_extension("role").display(),
            check = cli.with_extension("check").display(),
            code = cli.with_extension("code").display(),
            log = m.log.display(),
        ),
    );
    let shim = m.home.join(".opencodex-desktop/bin/ocx");
    exe(
        &shim,
        &format!(
            "#!/bin/sh\n# OpenCodex Desktop ocx shim v1\n_ocx_cli='{}'\nexec \"$_ocx_cli\" \"$@\"\n",
            cli.display()
        ),
    );
    shim.parent().unwrap().to_path_buf()
}

/// What the fake Desktop of [headless_desktop_applying] answers to its check from now on.
#[cfg(unix)]
fn desktop_check(m: &Machine, check: &str, code: i32) {
    let cli = m.root.join("OpenCodex/ocx-cli");
    std::fs::write(cli.with_extension("check"), format!("{check}\n")).unwrap();
    std::fs::write(cli.with_extension("code"), code.to_string()).unwrap();
}

/// An OpenCodex Desktop whose own ocx updates headlessly is offered with the release that updater
/// reports and updated with `ocx update --desktop --json`; one without it stays the app's
/// (desktop_only_opencodex_is_shown_but_never_offered_or_run).
#[cfg(unix)]
#[tokio::test]
async fn a_desktop_opencodex_with_a_headless_updater_updates_through_it() {
    let m = Machine::new();
    let bin = headless_desktop(
        &m,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"available","exitCode":0,"installedVersion":"2.100.12","targetVersion":"2.100.14","message":"available"}"#,
        0,
    );
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(ocx.selectable, "{ocx:?}");
    assert_eq!(ocx.available_version.as_deref(), Some("2.100.14"));
    let outcome = live.apply_runtime_update(&local(), ocx).await.unwrap();
    assert_eq!(outcome.to_version.as_deref(), Some("2.100.14"));
    assert_eq!(m.changes(), "desktop-cli update --desktop --json\n");
}

/// Exit 2 on macOS or Linux: OpenCodex installed the new version but its old runtime still serves,
/// and there `ocx update --desktop --json` only reports it again (OpenCodex src/desktop-update/
/// headless.ts reports a stale POSIX runtime with its owner's command, never restarts it), so the
/// row says so in OpenCodex's words, with its command, and is not offered.
#[cfg(unix)]
#[tokio::test]
async fn a_desktop_whose_old_runtime_still_serves_says_so() {
    let m = Machine::new();
    let bin = headless_desktop(
        &m,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"old-runtime-serving","exitCode":2,"platform":"linux","installedVersion":"2.100.12","targetVersion":"2.100.12","runtime":{"pid":7,"port":10100,"version":"2.100.11"},"message":"OpenCodex Desktop 2.100.12 is installed, but the running proxy still serves 2.100.11. Replace it: run 'ocx service restart' if a background service runs the proxy, otherwise quit and reopen OpenCodex Desktop."}"#,
        2,
    );
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(!ocx.selectable, "{ocx:?}");
    let reason = ocx.reason.as_deref().unwrap_or("");
    assert!(reason.contains("still serves 2.100.11"), "{ocx:?}");
    assert!(reason.contains("ocx service restart"), "{ocx:?}");
    assert_eq!(m.changes(), "");
}

/// Exit 2 on Windows: there `ocx update --desktop --json` itself replaces the old runtime (OpenCodex
/// src/desktop-update/headless.ts restarts a stale Windows runtime and reports `runtime-replaced`),
/// so the row offers exactly that, from the version still serving to the installed one, instead of
/// a dead end (before: refused, and an installed version equal to the feed read as up to date).
#[cfg(unix)]
#[tokio::test]
async fn a_windows_desktop_whose_old_runtime_still_serves_is_offered_its_replacement() {
    let m = Machine::new();
    let bin = headless_desktop_applying(
        &m,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"old-runtime-serving","exitCode":2,"platform":"windows","installedVersion":"2.100.12","targetVersion":"2.100.12","runtime":{"pid":7,"port":10100,"version":"2.100.11"},"message":"OpenCodex Desktop 2.100.12 is installed, but the running proxy still serves 2.100.11. Replace it with: ocx update --desktop"}"#,
        2,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"runtime-replaced","exitCode":0,"platform":"windows","installedVersion":"2.100.12","targetVersion":"2.100.12","runtime":{"pid":8,"port":10100,"version":"2.100.12"},"message":"OpenCodex Desktop 2.100.12 is installed and the proxy on port 10100 serves 2.100.12."}"#,
        "opencodex 2.100.12",
    );
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(ocx.selectable, "{ocx:?}");
    assert_eq!(ocx.current_version.as_deref(), Some("2.100.11"));
    assert_eq!(ocx.available_version.as_deref(), Some("2.100.12"));
    let outcome = live.apply_runtime_update(&local(), ocx).await.unwrap();
    assert_eq!(outcome.from_version.as_deref(), Some("2.100.11"));
    assert_eq!(outcome.to_version.as_deref(), Some("2.100.12"));
    assert_eq!(m.changes(), "desktop-cli update --desktop --json\n");
}

/// The same Windows offer at apply time: a check that no longer answers stops the apply (the
/// installed version equals the offer, so reading it alone would call the old runtime current),
/// and a check saying the runtime was replaced meanwhile makes it already current.
#[cfg(unix)]
#[tokio::test]
async fn a_windows_stale_runtime_offer_needs_its_check_again_at_apply() {
    let m = Machine::new();
    let bin = headless_desktop_applying(
        &m,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"old-runtime-serving","exitCode":2,"platform":"windows","installedVersion":"2.100.12","targetVersion":"2.100.12","runtime":{"pid":7,"port":10100,"version":"2.100.11"},"message":"stale"}"#,
        2,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"runtime-replaced","exitCode":0,"platform":"windows","installedVersion":"2.100.12","targetVersion":"2.100.12","message":"replaced"}"#,
        "opencodex 2.100.12",
    );
    m.record(&[&bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(ocx.selectable, "{ocx:?}");
    desktop_check(&m, "not json", 3);
    let err = live.apply_runtime_update(&local(), ocx).await.unwrap_err();
    assert!(err.contains("did not confirm"), "{err}");
    assert_eq!(m.changes(), "");
    desktop_check(
        &m,
        r#"{"schema":"ocx.desktop.headless-update/1","outcome":"up-to-date","exitCode":0,"platform":"windows","installedVersion":"2.100.12","targetVersion":"2.100.12","runtime":{"pid":8,"port":10100,"version":"2.100.12"},"message":"up to date"}"#,
        0,
    );
    let outcome = live.apply_runtime_update(&local(), ocx).await.unwrap();
    assert_eq!(outcome.status, FleetApplyItemStatus::AlreadyCurrent);
    assert_eq!(m.changes(), "");
}

/// cc-01/03/04/05 through the live backend: a machine whose only OpenCodex is the `ocx-child` an
/// OpenCodex Remote Link Home planted shows it as that Home's Child, with its link protocol version
/// and no release to offer, and GOAT runs nothing on it.
#[cfg(unix)]
#[tokio::test]
async fn a_planted_ocx_child_is_shown_as_a_child_and_never_offered() {
    use crate::service::runtime_install::tests::link_child_cli;
    let m = Machine::new();
    exe(
        &m.home.join(".cache/opencodex/bin/ocx-child"),
        &link_child_cli(&m.log, "client", true),
    );
    m.record(&[]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(!ocx.selectable, "{ocx:?}");
    assert_eq!(ocx.current_version.as_deref(), Some("2.98.0"));
    assert_eq!(ocx.available_version, None, "{ocx:?}");
    assert_eq!(ocx.open_codex_role, Some(OpenCodexRole::Child));
    let reason = ocx.reason.clone().unwrap_or_default();
    assert!(reason.contains("ocx-child"), "{ocx:?}");
    // Nothing to offer: an apply asked anyway is refused before anything runs.
    assert!(live.apply_runtime_update(&local(), ocx).await.is_err());
    assert_eq!(
        m.log(),
        "",
        "GOAT ran ocx-child beyond --version and status"
    );
}

/// #4748 through the live backend: `claude update` refused by a loopback proxy is retried once
/// without it, and the row reports the new version.
#[cfg(unix)]
#[tokio::test]
async fn a_claude_update_through_a_dead_loopback_proxy_is_retried_direct() {
    let m = Machine::new();
    let native = m.home.join(".local/share/claude/versions/current");
    let state = native.with_extension("version");
    std::fs::create_dir_all(native.parent().unwrap()).unwrap();
    std::fs::write(&state, "2.0.0 (Claude Code)\n").unwrap();
    exe(
        &native,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then cat '{state}'; exit 0; fi\n\
             echo \"claude $*\" >> '{log}'\n\
             if [ -z \"$CLAUDE_CONFIG_DIR\" ]; then echo 'connect ECONNREFUSED 127.0.0.1:10200' >&2; exit 1; fi\n\
             echo '2.0.1 (Claude Code)' > '{state}'\n",
            state = state.display(),
            log = m.log.display(),
        ),
    );
    let local_bin = m.home.join(".local/bin");
    link(&native, &local_bin.join("claude"));
    m.record(&[&local_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let claude = entry(&rows, "claude");
    assert!(claude.selectable, "{claude:?}");
    let outcome = live.apply_runtime_update(&local(), claude).await.unwrap();
    assert_eq!(outcome.to_version.as_deref(), Some("2.0.1"));
    assert_eq!(m.changes(), "claude update\nclaude update\n");
}

/// #4749 through the live backend: Cursor's agent CLI gets its latest release from Cursor's
/// installer script and updates with `agent update`.
#[cfg(unix)]
#[tokio::test]
async fn the_cursor_agent_cli_is_checked_against_its_installer_and_updates_itself() {
    let m = Machine::new();
    let agent = m
        .home
        .join(".local/share/cursor-agent/versions/2026.12.04-3564be9/cursor-agent");
    m.runtime(
        &agent,
        "agent",
        "2026.12.04-3564be9",
        OnUpdate::Bump("2026.12.05-aaaaaaa"),
    );
    let local_bin = m.home.join(".local/bin");
    link(&agent, &local_bin.join("agent"));
    m.record(&[&local_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let cursor = entry(&rows, "cursor");
    assert!(cursor.selectable, "{cursor:?}");
    assert_eq!(
        cursor.available_version.as_deref(),
        Some("2026.12.05-aaaaaaa")
    );
    let outcome = live.apply_runtime_update(&local(), cursor).await.unwrap();
    assert_eq!(outcome.to_version.as_deref(), Some("2026.12.05-aaaaaaa"));
    assert_eq!(m.changes(), "agent update\n");
}

/// macmini-cf 2026-12-16: `agent update` on a Cursor Agent nobody signed in to fails
/// "[unauthenticated]"; the failure says to sign in, and keeps what the agent printed.
#[cfg(unix)]
#[tokio::test]
async fn a_signed_out_cursor_agent_update_says_to_sign_in() {
    let m = Machine::new();
    let agent = m
        .home
        .join(".local/share/cursor-agent/versions/2026.09.18-9a7762b/cursor-agent");
    m.runtime(
        &agent,
        "agent",
        "2026.09.18-9a7762b",
        OnUpdate::Outcome(
            1,
            "Checking for updates...",
            "Error: Update failed: [unauthenticated] Error",
        ),
    );
    let local_bin = m.home.join(".local/bin");
    link(&agent, &local_bin.join("agent"));
    m.record(&[&local_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let result = super::entries::execute_runtime_apply_with_timeout(
        &live,
        &local(),
        entry(&rows, "cursor"),
        Duration::from_secs(60),
    )
    .await;
    let error = result.error.unwrap_or_default();
    assert!(error.contains("[unauthenticated]"), "{error}");
    assert!(error.contains("agent login"), "{error}");
}

/// An npm update can leave Codex without its platform package (`omit=optional` in a user npm
/// config): the update exits 0 but `codex --version` fails. That is never an update, and the
/// failure carries Codex's own message and what to do.
#[cfg(unix)]
#[tokio::test]
async fn an_update_after_which_the_runtime_cannot_start_is_a_failure_with_its_message() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    let broken = agy.with_extension("broken");
    exe(
        &agy,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then\n  if [ -e '{b}' ]; then echo 'Missing optional dependency @openai/codex-darwin-arm64. Reinstall Codex: npm install -g @openai/codex@latest' >&2; exit 1; fi\n  echo 1.5.22; exit 0\nfi\n[ \"$1\" = update ] || exit 1\n: > '{b}'\n",
            b = broken.display()
        ),
    );
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let result = super::entries::execute_runtime_apply_with_timeout(
        &live,
        &local(),
        entry(&rows, "agy"),
        Duration::from_secs(60),
    )
    .await;
    assert_eq!(result.status, FleetApplyItemStatus::Failed, "{result:?}");
    let error = result.error.unwrap_or_default();
    assert!(
        error.contains("Missing optional dependency @openai/codex-darwin-arm64"),
        "{error}"
    );
    assert!(error.contains("--include=optional"), "{error}");
}

/// #4769: a Node warning on stderr is never a version: the probe and the check after the update
/// read the version from stdout.
#[cfg(unix)]
#[tokio::test]
async fn a_warning_on_stderr_is_not_the_version() {
    let m = Machine::new();
    let real = m.root.join("real/agy-real");
    m.runtime(&real, "agy", "1.5.22", OnUpdate::Bump("1.5.24"));
    let agy = m.home.join(".local/bin/agy");
    m.noisy(
        &agy,
        &real,
        "(node:4242) ExperimentalWarning: SQLite is an experimental feature",
        None,
    );
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    assert_eq!(row.current_version.as_deref(), Some("1.5.22"), "{row:?}");
    let outcome = live.apply_runtime_update(&local(), row).await.unwrap();
    assert_eq!(outcome.status, FleetApplyItemStatus::Updated);
    assert_eq!(outcome.to_version.as_deref(), Some("1.5.24"));
}

/// #4769: a \`--version\` that fails gives no version, whatever it printed.
#[cfg(unix)]
#[tokio::test]
async fn a_failing_version_command_gives_no_version() {
    let m = Machine::new();
    let real = m.root.join("real/agy-real");
    m.runtime(&real, "agy", "1.5.22", OnUpdate::Nothing);
    let agy = m.home.join(".local/bin/agy");
    m.noisy(
        &agy,
        &real,
        "env: node: No such file or directory",
        Some(127),
    );
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    assert_eq!(entry(&rows, "agy").current_version, None, "{rows:?}");
}

/// #4769: an update that leaves an older version than before is not an update.
#[cfg(unix)]
#[tokio::test]
async fn an_update_that_went_back_is_not_updated() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Bump("1.5.20"));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let err = live
        .apply_runtime_update(&local(), entry(&rows, "agy"))
        .await
        .unwrap_err();
    assert!(err.contains("1.5.20"), "{err}");
}

/// A CLI that updates itself may land past the offered version: that is an update.
#[cfg(unix)]
#[tokio::test]
async fn a_self_update_past_the_offered_version_is_updated() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Bump("1.5.30"));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let done = live
        .apply_runtime_update(&local(), entry(&rows, "agy"))
        .await
        .unwrap();
    assert_eq!(done.to_version.as_deref(), Some("1.5.30"));
}

/// #4769: npm installs exactly the offered version; landing anywhere else is not an update.
#[cfg(unix)]
#[tokio::test]
async fn an_npm_update_that_lands_off_the_offered_version_is_not_updated() {
    let m = Machine::new();
    let prefix = m.npm_prefix("0.170.0", "1.0.100");
    std::fs::write(prefix.join("lands-on"), "0.175.0\n").unwrap();
    m.record(&[&prefix.join("bin")]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let codex = entry(&rows, "codex");
    assert_eq!(
        codex.available_version.as_deref(),
        Some("0.174.0"),
        "{codex:?}"
    );
    let err = live
        .apply_runtime_update(&local(), codex)
        .await
        .unwrap_err();
    assert!(err.contains("0.175.0") && err.contains("0.174.0"), "{err}");
}

/// #4769: two npm CLIs in one prefix update one after the other, never at once.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_npm_updates_in_one_prefix_take_turns() {
    let m = Machine::new();
    let prefix = m.npm_prefix("0.170.0", "1.0.100");
    m.record(&[&prefix.join("bin")]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let (codex, opencode) = (entry(&rows, "codex"), entry(&rows, "opencode"));
    assert!(codex.selectable && opencode.selectable, "{rows:?}");
    let target = local();
    let (a, b) = tokio::join!(
        live.apply_runtime_update(&target, codex),
        live.apply_runtime_update(&target, opencode)
    );
    assert_eq!(a.unwrap().to_version.as_deref(), Some("0.174.0"));
    assert_eq!(b.unwrap().to_version.as_deref(), Some("1.0.200"));
    let log = m.log();
    assert!(!log.contains("OVERLAP"), "{log}");
    assert_eq!(
        log.lines().filter(|l| l.starts_with("npm install")).count(),
        2,
        "{log}"
    );
}

/// #4769: an apply answers inside its own time limit. An installer still running when the limit
/// nears is reported as still running (it is left to finish), never as a bare apply timeout.
#[cfg(unix)]
#[tokio::test]
async fn a_slow_update_is_reported_inside_the_apply_limit() {
    let m = Machine::new();
    let gate: &'static Path = Box::leak(m.root.join("let-it-finish").into_boxed_path());
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::BumpAfter("1.5.24", gate));
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let result = super::entries::execute_runtime_apply_with_timeout(
        &live,
        &local(),
        entry(&rows, "agy"),
        Duration::from_secs(10),
    )
    .await;
    let error = result.error.unwrap_or_default();
    assert!(error.contains("still running"), "{error}");
    std::fs::write(gate, "").unwrap();
    // Bounded: the installer ends within its own 30 s loop once the gate exists.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::fs::read_to_string(agy.with_extension("version")).unwrap() != "1.5.24\n" {
        assert!(
            std::time::Instant::now() < deadline,
            "the installer never finished"
        );
        // discipline-allow: test-fixed-sleep bounded poll for the installer's own end
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
/// The install fixtures run beside tests that claim this process's server updater (one at a time,
/// `CLAIM_TEST_LOCK`): a claim held by an unrelated test never refuses a fixture's update.
#[cfg(unix)]
#[tokio::test]
async fn a_server_updater_claimed_by_another_test_does_not_refuse_fixture_updates() {
    let _serial = crate::service::auto_update::CLAIM_TEST_LOCK.lock().await;
    let claim = crate::service::auto_update::claim_server_updater().unwrap();
    let m = Machine::new();
    let npm_bin = m.npm_ocx("2.100.12", OnUpdate::Bump("2.100.14"), "2.100.14");
    m.role(
        &npm_bin.join("../lib/node_modules/@bitkyc08/opencodex/bin/ocx.mjs"),
        Some("{}"),
    );
    m.record(&[&npm_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let cli = entry(&rows, OPENCODEX_RUNTIME);
    let applied = live.apply_runtime_update(&local(), cli).await;
    drop(claim);
    applied.unwrap();
}

/// jun's MacBook Pro 2026-12-16: the Vite+ `pi` (deprecated @mariozechner/pi-coding-agent 0.73.1)
/// exits 0 and prints its version on stderr only. Its version is read there when stdout is empty,
/// before and after an update; a warning beside a version on stdout still never counts (#4769).
#[cfg(unix)]
#[tokio::test]
async fn a_version_printed_only_on_stderr_is_read_before_and_after_an_update() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    let state = agy.with_extension("version");
    std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
    std::fs::write(&state, "1.5.22\n").unwrap();
    exe(
        &agy,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then cat '{s}' >&2; exit 0; fi\n[ \"$1\" = update ] || exit 1\nprintf '%s\\n' 1.5.24 > '{s}'\n",
            s = state.display()
        ),
    );
    m.record(&[agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    assert_eq!(row.current_version.as_deref(), Some("1.5.22"), "{row:?}");
    let outcome = live.apply_runtime_update(&local(), row).await.unwrap();
    assert_eq!(outcome.to_version.as_deref(), Some("1.5.24"));
}

/// Review round 1 (P2): a first copy on PATH that exits 0 and prints nothing has no version, so
/// the probe goes on to the later working copy.
#[cfg(unix)]
#[tokio::test]
async fn a_first_copy_that_prints_nothing_falls_back_to_a_later_working_copy() {
    let m = Machine::new();
    let quiet = m.home.join("shims/agy");
    exe(&quiet, "#!/bin/sh\nexit 0\n");
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Bump("1.5.24"));
    m.record(&[quiet.parent().unwrap(), agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    assert_eq!(row.current_version.as_deref(), Some("1.5.22"), "{row:?}");
}

/// Review round 1 (P2): the version comes from one `--version` run; a second run that fails with
/// version-shaped text is never read as the installed version.
#[cfg(unix)]
#[tokio::test]
async fn a_failing_second_version_run_is_never_read_as_the_version() {
    let m = Machine::new();
    let flaky = m.home.join("shims/agy");
    let ran = flaky.with_extension("ran");
    exe(
        &flaky,
        &format!(
            "#!/bin/sh\nif [ -e '{r}' ]; then echo 'error: needs 9.9.9' >&2; exit 1; fi\n: > '{r}'\nexit 0\n",
            r = ran.display()
        ),
    );
    let agy = m.home.join(".local/bin/agy");
    m.runtime(&agy, "agy", "1.5.22", OnUpdate::Bump("1.5.24"));
    m.record(&[flaky.parent().unwrap(), agy.parent().unwrap()]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let row = entry(&rows, "agy");
    assert_eq!(row.current_version.as_deref(), Some("1.5.22"), "{row:?}");
}

/// Stopping a local command (its timeout drops it the same way) ends what the program has started.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_local_command_leaves_nothing_running() {
    let held = Arc::new(goat2_host_testkit::held_git::HeldGit::waiting());
    let command = tokio::spawn({
        let held = Arc::clone(&held);
        async move {
            let live = LiveFleetBackend::new("This machine", "0.0.0", None, Arc::new(Vec::new));
            let dir = held.dir().to_str().unwrap().to_owned();
            let mut args = vec!["-C", dir.as_str()];
            args.extend(held.args());
            live.run_local_command(std::ffi::OsStr::new("git"), &args, Duration::from_secs(60))
                .await
        }
    });
    let pid = held.started();
    command.abort();
    let _ = command.await;
    assert!(held.ends(pid), "a process outlived the stopped command");
}

/// Decommission (OpenCodex cleanup): every runtime program GOAT starts on this machine, the probe's `sh` and a native
/// program alike, leaves the host's runtime environment (identity, ports, tokens) behind.
#[test]
fn runtime_commands_never_inherit_the_host_runtime_environment() {
    let removed = |cmd: &tokio::process::Command, key: &str| {
        cmd.as_std()
            .get_envs()
            .any(|(k, v)| k == std::ffi::OsStr::new(key) && v.is_none())
    };
    let native =
        crate::service::runtime_install_windows::native_command(std::path::Path::new("ocx"));
    for key in ["GOAT2_HOST_TOKEN", "GOAT2_DATA_DIR", "ELECTRON_RUN_AS_NODE"] {
        assert!(removed(&native, key), "native_command keeps {key}");
    }
    #[cfg(unix)]
    {
        let live = LiveFleetBackend::new("This machine", "0.0.0", None, Arc::new(Vec::new));
        let local = mk_target("local", "local", "This machine", true, &[]);
        let sh = live.runtime_command(&local, "true").unwrap();
        for key in ["GOAT2_HOST_TOKEN", "GOAT2_DATA_DIR", "ELECTRON_RUN_AS_NODE"] {
            assert!(removed(&sh, key), "the probe's sh keeps {key}");
        }
    }
}

/// Decommission (OpenCodex cleanup): this machine's own `ocx` is found by the runtime probe and run with an argv:
/// `link status --json`, then a plain `link revoke --link-id <id> --json` (no --force, no --purge) with nothing on stdin;
/// only an answer naming that link id counts. No OpenCodex installed reads as such.
#[cfg(unix)]
#[tokio::test]
async fn the_local_home_reads_and_plainly_revokes_its_links() {
    use crate::service::opencodex_home_links::HomeLinksRead;
    const LINK: &str = "lnk_00000000000000aa";
    let m = Machine::new();
    let live = backend(&m).await;
    m.record(&[]);
    assert_eq!(live.local_home_links().await, HomeLinksRead::NoOpenCodex);
    assert!(!live.local_home_link_revoke(LINK).await);

    let bin = m.root.join("ocx-bin");
    let ocx = bin.join("ocx");
    let status = r#"{"links":[{"id":"lnk_00000000000000aa","alias":"vm-1","lease":{"instanceId":"vm-1","generation":2,"expiresAt":"2030-01-01T00:00:00Z"}}]}"#;
    exe(
        &ocx,
        &format!(
            "#!/bin/sh
if [ \"$1\" = \"--version\" ]; then echo 2.120.0; exit 0; fi
             echo \"ocx $*\" >> '{log}'
             if [ \"$1 $2\" = \"link status\" ]; then echo '{status}'; exit 0; fi
             if [ \"$1 $2\" = \"link revoke\" ]; then
               if read -r line; then echo \"stdin $line\" >> '{log}'; else echo 'stdin empty' >> '{log}'; fi
               [ \"$4\" = '{LINK}' ] && printf '{{\"linkId\":\"%s\"}}\\n' \"$4\" && exit 0
               echo 'Link not found' >&2; exit 1
             fi
exit 0
",
            log = m.log.display()
        ),
    );
    m.record(&[&bin]);
    let live = backend(&m).await;
    assert_eq!(
        live.local_home_links().await,
        HomeLinksRead::Links(format!("{status}\n"))
    );
    assert!(live.local_home_link_revoke(LINK).await);
    assert!(!live.local_home_link_revoke("lnk_00000000000000bb").await);
    assert!(!live.local_home_link_revoke("not-a-link").await);
    let log = m.log();
    assert!(log.contains("ocx link status --json\n"), "{log}");
    assert!(
        log.contains(&format!(
            "ocx link revoke --link-id {LINK} --json\nstdin empty\n"
        )),
        "{log}"
    );
    assert!(
        !log.contains("--force") && !log.contains("--purge") && !log.contains("not-a-link"),
        "{log}"
    );
}

/// Grok-only machines (both `agent` and `cursor-agent` linked to `~/.grok/bin/agent-host`) emit
/// no spurious Cursor row in the fleet updater.
#[cfg(unix)]
#[tokio::test]
async fn grok_only_machine_emits_no_cursor_update_row() {
    let m = Machine::new();
    let local_bin = m.home.join(".local/bin");
    let grok_host = m.home.join(".grok/bin/agent-host");
    m.runtime(
        &grok_host,
        "grok-host",
        "grok 2.0.21 [unified]",
        OnUpdate::Nothing,
    );
    link(&grok_host, &local_bin.join("agent"));
    link(&grok_host, &local_bin.join("cursor-agent"));
    m.record(&[&local_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    assert!(
        rows.iter().all(|r| r.runtime != "cursor"),
        "Grok-only machine must not emit a cursor row: {rows:#?}"
    );
}

/// A writable standalone OpenCodex binary under `usr/local/bin/ocx` updates through `ocx`'s pinned
/// orchestrated update flow.
#[cfg(unix)]
#[tokio::test]
async fn standalone_writable_usr_local_ocx_updates_through_pinned_ocx() {
    let m = Machine::new();
    let sys_bin = m.root.join("usr/local/bin");
    let ocx_bin = sys_bin.join("ocx");
    m.runtime(
        &ocx_bin,
        "sys-ocx",
        "opencodex 2.100.12",
        OnUpdate::Bump("2.100.14"),
    );
    m.role(&ocx_bin, Some("{}"));
    m.record(&[&sys_bin]);
    let live = backend(&m).await;
    let rows = rows(&live).await;
    let ocx = entry(&rows, OPENCODEX_RUNTIME);
    assert!(ocx.selectable && ocx.update_available, "{ocx:?}");
    let done = live.apply_runtime_update(&local(), ocx).await.unwrap();
    assert_eq!(done.to_version.as_deref(), Some("2.100.14"));
    assert_eq!(
        m.changes(),
        "sys-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef\n"
    );
}
