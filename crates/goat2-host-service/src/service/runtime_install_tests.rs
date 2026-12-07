//! Install kinds against fixture layouts: the real probe script runs under `sh` with a fake HOME
//! and a recorded login PATH, and fake CLIs log every run that is not `--version`.

#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;

use super::*;

/// A plan token of the shape OpenCodex issues.
#[cfg(unix)]
const TOKEN: &str = "tok_0123456789abcdef";

#[cfg(unix)]
fn exe(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Written beside it and copied by a separate process, so no sibling test's fork holds this
    // executable open for writing when it runs (Linux ETXTBSY).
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

/// The shell tools the probe script and the fake CLIs use, linked into `<root>/tools`. A fixture's
/// login PATH ends there instead of /usr/bin:/bin, so a machine's own runtimes (a global
/// /usr/bin/codex, npm, claude) never join a fixture (goat2_fleet_health's lidge run, 2026-12-05).
#[cfg(unix)]
pub(crate) fn fixture_tools(root: &Path) -> PathBuf {
    let dir = root.join("tools");
    if dir.is_dir() {
        return dir;
    }
    std::fs::create_dir_all(&dir).unwrap();
    for tool in [
        "sh", "head", "awk", "sed", "grep", "tr", "realpath", "readlink", "cat", "cut", "uname",
        "sleep",
    ] {
        if let Some(found) = ["/bin", "/usr/bin"]
            .iter()
            .map(|d| Path::new(d).join(tool))
            .find(|p| p.exists())
        {
            std::os::unix::fs::symlink(found, dir.join(tool)).unwrap();
        }
    }
    dir
}

#[cfg(unix)]
struct Machine {
    _dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    log: PathBuf,
}

/// A fake CLI: prints `version` for `--version`, logs `<label> <args> PATH1=<first PATH entry>` otherwise.
#[cfg(unix)]
fn cli(label: &str, version: &str, log: &Path) -> String {
    format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo '{version}'; exit 0; fi\n\
         echo \"{label} $* PATH1=$(echo \"$PATH\" | cut -d: -f1)\" >> '{}'\n",
        log.display()
    )
}

#[cfg(unix)]
impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Real paths: macOS tempdirs live behind /var -> /private/var.
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home");
        let data = root.join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let log = root.join("log");
        std::fs::write(&log, "").unwrap();
        Self {
            _dir: dir,
            root,
            home,
            data,
            log,
        }
    }

    /// Records a login PATH of `dirs` (then the system dirs) and provider binaries.
    fn record(&self, dirs: &[&Path], bins: &[(&str, &Path)]) {
        let mut path: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        path.push(fixture_tools(&self.root).display().to_string());
        write_record(
            &self.data,
            &RuntimeLocations {
                login_path: path.join(":"),
                binaries: bins
                    .iter()
                    .map(|(r, p)| ((*r).to_owned(), p.display().to_string()))
                    .collect(),
            },
        )
        .unwrap();
    }

    fn login_path(&self) -> String {
        parse_record(&std::fs::read_to_string(self.data.join(RECORD_FILE)).unwrap())
            .unwrap()
            .login_path
    }

    /// Runs `script` as the fleet updater does here: `sh -c` with this HOME and a bare system PATH.
    fn run(&self, script: &str) -> (i32, String, String) {
        let out = Command::new("sh")
            .arg("-c")
            .arg(script)
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn probe(&self) -> ProbeFacts {
        let (code, stdout, stderr) = self.run(&probe_script(
            Some(&self.data.join(RECORD_FILE)),
            true,
            Some(&self.apps()),
        ));
        assert_eq!(code, 0, "probe failed: {stderr}");
        parse_probe(&stdout)
    }

    /// The fixture's own app folders: the probe never looks at the machine's /Applications
    /// (Desk A train 29: a Mac with OpenCodex.app installed added a row to every fixture).
    fn apps(&self) -> Vec<PathBuf> {
        vec![
            self.root.join("Applications"),
            self.home.join("Applications"),
        ]
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap()
    }

    /// A global npm prefix holding `package` with `bin` linked to its entry script, and the
    /// prefix's own npm (`prefix -g` answers `reports`, `view` answers 2.100.14, `install` is
    /// logged).
    fn npm_prefix(
        &self,
        name: &str,
        package: &str,
        bin: &str,
        version: &str,
        reports: Option<&Path>,
    ) -> PathBuf {
        let prefix = self.root.join(name);
        let entry = prefix
            .join("lib/node_modules")
            .join(package)
            .join("bin")
            .join(format!("{bin}.js"));
        exe(&entry, &cli(&format!("{name}-{bin}"), version, &self.log));
        std::fs::write(
            prefix
                .join("lib/node_modules")
                .join(package)
                .join("package.json"),
            format!("{{\"name\":\"{package}\",\"version\":\"{version}\"}}"),
        )
        .unwrap();
        link(&entry, &prefix.join("bin").join(bin));
        let reports = reports.unwrap_or(&prefix).display().to_string();
        exe(
            &prefix.join("bin/npm"),
            &format!(
                "#!/bin/sh\nif [ \"$1 $2\" = \"prefix -g\" ]; then echo '{reports}'; exit 0; fi\n\
                 if [ \"$1\" = view ]; then echo 2.100.14; exit 0; fi\n\
                 echo \"{name}-npm $* PATH1=$(echo \"$PATH\" | cut -d: -f1)\" >> '{}'\n",
                self.log.display()
            ),
        );
        prefix
    }

    /// OpenCodex Desktop's terminal command: its shim (marker, owner, `_ocx_cli`) and bundled CLI.
    fn desktop(&self, version: &str) -> PathBuf {
        let cli_path = self.root.join("Desktop it's/OpenCodex/ocx-cli");
        exe(&cli_path, &cli("desktop-cli", version, &self.log));
        let quoted = format!(
            "'{}'",
            cli_path.display().to_string().replace('\'', "'\"'\"'")
        );
        let shim = self.home.join(".opencodex-desktop/bin/ocx");
        exe(
            &shim,
            &format!(
                "#!/bin/sh\n# OpenCodex Desktop ocx shim v1\n# owner-id: test\n_ocx_cli={quoted}\nexec \"$_ocx_cli\" \"$@\"\n"
            ),
        );
        shim
    }
}

#[cfg(unix)]
fn row<'a>(rows: &'a [RuntimeInstall], name: &str) -> &'a RuntimeInstall {
    rows.iter()
        .find(|r| r.row == name)
        .unwrap_or_else(|| panic!("no {name} row in {rows:#?}"))
}

#[cfg(unix)]
#[test]
fn npm_only_opencodex_updates_with_its_own_pinned_ocx_and_npm() {
    let m = Machine::new();
    let prefix = m.npm_prefix("nvm-node", OPENCODEX_PACKAGE, "ocx", "2.100.12", None);
    m.record(&[&prefix.join("bin")], &[]);
    let rows = installs(&m.probe());
    assert_eq!(rows.len(), 1, "{rows:#?}");
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexPackage {
            installer: "npm",
            npm_prefix: Some(prefix.display().to_string())
        }
    );
    assert_eq!(ocx.version_text, "2.100.12");
    // OpenCodex's pinned update through the package's own launcher, its npm first on PATH.
    let update = update_command(ocx, &m.login_path(), "2.100.14", Some(TOKEN)).unwrap();
    let (code, _, stderr) = m.run(&update.script);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        m.log(),
        format!(
            "nvm-node-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef PATH1={}/bin\n",
            prefix.display()
        )
    );
}

#[cfg(unix)]
#[test]
fn app_only_opencodex_is_one_desktop_row_that_goat_never_updates() {
    let m = Machine::new();
    let shim = m.desktop("2.100.12");
    m.record(&[shim.parent().unwrap()], &[]);
    let rows = installs(&m.probe());
    assert_eq!(rows.len(), 1, "{rows:#?}");
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(ocx.kind, InstallKind::OpenCodexDesktop);
    assert_eq!(ocx.version_text, "2.100.12");
    assert_eq!(
        update_command(ocx, &m.login_path(), "2.100.14", Some(TOKEN)),
        Err(DESKTOP_MANAGED.to_owned())
    );
    assert_eq!(m.log(), "");
}

/// An OpenCodex.app bundle (no terminal shim) beside an npm CLI is its own Desktop row, found only
/// in the folders the probe is given.
#[cfg(unix)]
#[test]
fn an_app_bundle_beside_the_cli_is_its_own_desktop_row() {
    let m = Machine::new();
    let prefix = m.npm_prefix("node", OPENCODEX_PACKAGE, "ocx", "2.100.12", None);
    m.record(&[&prefix.join("bin")], &[]);
    assert_eq!(
        installs(&m.probe()).len(),
        1,
        "an app outside the fixture joined"
    );
    std::fs::create_dir_all(m.root.join("Applications/OpenCodex.app/Contents")).unwrap();
    let rows = installs(&m.probe());
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert!(matches!(
        row(&rows, OPENCODEX).kind,
        InstallKind::OpenCodexPackage {
            installer: "npm",
            ..
        }
    ));
    let app = row(&rows, OPENCODEX_DESKTOP);
    assert_eq!(app.kind, InstallKind::OpenCodexDesktop);
    assert_eq!(
        app.command,
        m.root
            .join("Applications/OpenCodex.app")
            .display()
            .to_string()
    );
    assert_eq!(
        update_command(app, &m.login_path(), "2.100.14", Some(TOKEN)),
        Err(DESKTOP_MANAGED.to_owned())
    );
}

#[cfg(unix)]
#[test]
fn both_installs_are_two_rows_and_neither_runs_the_others_updater() {
    for desktop_first in [false, true] {
        let m = Machine::new();
        let prefix = m.npm_prefix("node", OPENCODEX_PACKAGE, "ocx", "2.100.12", None);
        let shim = m.desktop("2.100.13");
        // Either the npm CLI or the Desktop shim comes first on the login PATH; the npm on that PATH
        // owns the package either way.
        let npm_bin = prefix.join("bin");
        let desktop_bin = shim.parent().unwrap();
        let dirs: [&Path; 2] = if desktop_first {
            [desktop_bin, &npm_bin]
        } else {
            [&npm_bin, desktop_bin]
        };
        m.record(&dirs, &[]);
        let rows = installs(&m.probe());
        assert_eq!(rows.len(), 2, "{rows:#?}");
        let cli = row(&rows, OPENCODEX);
        let app = row(&rows, OPENCODEX_DESKTOP);
        assert!(
            matches!(
                &cli.kind,
                InstallKind::OpenCodexPackage {
                    installer: "npm",
                    ..
                }
            ),
            "{cli:?}"
        );
        assert_eq!(cli.version_text, "2.100.12");
        assert_eq!(app.kind, InstallKind::OpenCodexDesktop);
        assert_eq!(app.version_text, "2.100.13");
        assert_eq!(
            update_command(app, &m.login_path(), "2.100.14", Some(TOKEN)),
            Err(DESKTOP_MANAGED.to_owned())
        );
        let update = update_command(cli, &m.login_path(), "2.100.14", Some(TOKEN)).unwrap();
        assert_eq!(m.run(&update.script).0, 0);
        let log = m.log();
        assert!(
            log.starts_with("node-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef "),
            "{log}"
        );
        assert!(
            !log.contains("desktop-cli"),
            "the Desktop install ran: {log}"
        );
    }
}

#[test]
fn opencodex_versions_gate_the_pinned_update() {
    assert_eq!(version_triple("opencodex 2.100.12"), Some([2, 100, 12]));
    assert_eq!(version_triple("v2.97.0-preview.1"), Some([2, 97, 0]));
    assert_eq!(version_triple("unknown"), None);
    let install = |version: &str| RuntimeInstall {
        row: OPENCODEX.into(),
        runtime: OPENCODEX.into(),
        command: "/p/bin/ocx".into(),
        real: "/p/lib/node_modules/@bitkyc08/opencodex/bin/ocx.mjs".into(),
        version_text: version.into(),
        kind: InstallKind::OpenCodexPackage {
            installer: "pnpm",
            npm_prefix: None,
        },
        shadowed: Vec::new(),
        first_on_path: true,
    };
    assert_eq!(install("2.97.0").refusal(), None);
    assert!(
        install("2.96.9")
            .refusal()
            .unwrap()
            .contains("manually once")
    );
    assert!(install("").refusal().unwrap().contains("manually once"));
}

/// A bun OpenCodex is the one package install with a pinned updater: ocx's orchestrated update.
#[cfg(unix)]
#[test]
fn a_bun_opencodex_updates_through_ocxs_pinned_orchestrated_update() {
    let m = Machine::new();
    let entry = m
        .home
        .join(".bun/install/global/node_modules/@bitkyc08/opencodex/bin/ocx.mjs");
    exe(&entry, &cli("bun-ocx", "2.100.12", &m.log));
    let bun_bin = m.home.join(".bun/bin");
    link(&entry, &bun_bin.join("ocx"));
    m.record(&[&bun_bin], &[]);
    let rows = installs(&m.probe());
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexPackage {
            installer: "bun",
            npm_prefix: None
        }
    );
    let update = update_command(ocx, &m.login_path(), "2.100.14", Some(TOKEN)).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert!(
        m.log().starts_with(
            "bun-ocx update --yes --json --version 2.100.14 --expect-plan tok_0123456789abcdef "
        ),
        "{}",
        m.log()
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_or_shimmed_binary_is_classified_by_its_real_path() {
    let m = Machine::new();
    let prefix = m.npm_prefix("node", OPENCODEX_PACKAGE, "ocx", "2.100.12", None);
    let local_bin = m.home.join(".local/bin");
    link(&prefix.join("bin/ocx"), &local_bin.join("ocx"));
    // Codex from its standalone installer, linked into ~/.local/bin.
    let standalone = m
        .home
        .join(".codex/packages/standalone/releases/0.167.2/bin/codex");
    exe(
        &standalone,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codex-cli 0.167.2'; exit 0; fi\n\
             echo \"standalone-codex $* CODEX_HOME=$CODEX_HOME\" >> '{}'\n",
            m.log.display()
        ),
    );
    link(&standalone, &local_bin.join("codex"));
    // pi behind a Volta shim.
    let volta = m.home.join(".volta/bin");
    exe(&volta.join("volta-shim"), &cli("volta", "1.0.0", &m.log));
    link(&volta.join("volta-shim"), &volta.join("pi"));
    m.record(&[&local_bin, &volta], &[]);
    let rows = installs(&m.probe());
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(ocx.command, local_bin.join("ocx").display().to_string());
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexPackage {
            installer: "npm",
            npm_prefix: Some(prefix.display().to_string())
        }
    );
    let codex_home = m.home.join(".codex").display().to_string();
    assert_eq!(
        row(&rows, "codex").kind,
        InstallKind::SelfUpdating {
            args: &["update"],
            codex_home: Some(codex_home.clone())
        }
    );
    // An account home the host set must not redirect the standalone updater (GOAT 1
    // CodexDriver.ts:78-107).
    let codex = update_command(row(&rows, "codex"), &m.login_path(), "0.168.0", None).unwrap();
    let (code, _, _) = m.run(&format!(
        "CODEX_HOME=/elsewhere/account; export CODEX_HOME\n{}",
        codex.script
    ));
    assert_eq!(code, 0);
    assert_eq!(
        m.log(),
        format!("standalone-codex update CODEX_HOME={codex_home}\n")
    );
    match &row(&rows, "pi").kind {
        InstallKind::Refused(why) => assert!(why.contains("Volta"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn an_npm_cli_updates_with_the_npm_and_prefix_that_installed_it() {
    let m = Machine::new();
    let prefix = m.npm_prefix(
        "nvm-v26",
        "@openai/codex",
        "codex",
        "codex-cli 0.167.0",
        None,
    );
    m.record(&[&prefix.join("bin")], &[]);
    let rows = installs(&m.probe());
    let codex = row(&rows, "codex");
    assert_eq!(
        codex.kind,
        InstallKind::NpmGlobal {
            prefix: prefix.display().to_string(),
            package: "@openai/codex"
        }
    );
    let update = update_command(codex, &m.login_path(), "0.168.0", None).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert_eq!(
        m.log(),
        format!(
            "nvm-v26-npm install -g --prefix {p} --allow-scripts=@openai/codex @openai/codex@0.168.0 PATH1={p}/bin\n",
            p = prefix.display()
        )
    );
}

#[cfg(unix)]
#[test]
fn an_npm_prefix_whose_npm_reports_another_prefix_is_refused() {
    let m = Machine::new();
    let elsewhere = m.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let prefix = m.npm_prefix(
        "node",
        "@openai/codex",
        "codex",
        "0.167.0",
        Some(&elsewhere),
    );
    m.record(&[&prefix.join("bin")], &[]);
    match &row(&installs(&m.probe()), "codex").kind {
        InstallKind::Refused(why) => assert!(why.contains("will not guess"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// cc-02 (live dry run 2026-12-05): ocx -> ~/.local/share/goat/opencodex/2.92.0-bun-linux-x64/ocx.
#[cfg(unix)]
#[test]
fn goat_1s_pinned_opencodex_is_left_to_goat_1() {
    let m = Machine::new();
    let managed = m
        .home
        .join(".local/share/goat/opencodex/2.92.0-bun-linux-x64/ocx");
    exe(&managed, &cli("goat1-ocx", "opencodex 2.92.0", &m.log));
    let local_bin = m.home.join(".local/bin");
    link(&managed, &local_bin.join("ocx"));
    m.record(&[&local_bin], &[]);
    let rows = installs(&m.probe());
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(ocx.kind, InstallKind::Refused(GOAT1_MANAGED.into()));
    assert_eq!(
        update_command(ocx, &m.login_path(), "2.100.14", Some(TOKEN)),
        Err(GOAT1_MANAGED.to_owned())
    );
}

#[cfg(unix)]
#[test]
fn agy_only_on_the_recorded_login_path_updates_by_its_absolute_path() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    exe(&agy, &cli("agy", "1.5.22", &m.log));
    m.record(&[agy.parent().unwrap()], &[]);
    let rows = installs(&m.probe());
    let row = row(&rows, "agy");
    assert_eq!(row.kind, InstallKind::native(&["update"]));
    assert_eq!(row.version_text, "1.5.22");
    let update = update_command(row, &m.login_path(), "1.5.24", None).unwrap();
    assert!(
        update
            .script
            .contains(&format!("exec '{}' 'update'", agy.display())),
        "{}",
        update.script
    );
    // The shell that runs it has only /usr/bin:/bin, like a non-login SSH shell.
    let (code, _, stderr) = m.run(&update.script);
    assert_eq!(code, 0, "{stderr}");
    assert!(m.log().starts_with("agy update "), "{}", m.log());
}

/// cc-09 (2026-12-05): a vendor-installed Codex in ~/.local/bin is first on the login PATH and an
/// npm copy sits further down. The copy that runs is the one updated (GOAT 1 updates the
/// provider's resolved command, maintenanceCache.ts:9-12); the npm copy is untouched and named.
#[cfg(unix)]
#[test]
fn the_copy_first_on_the_login_path_is_the_one_updated_and_others_are_named() {
    let m = Machine::new();
    let standalone = m
        .home
        .join(".codex/packages/standalone/releases/0.167.2/bin/codex");
    exe(
        &standalone,
        &cli("standalone-codex", "codex-cli 0.167.2", &m.log),
    );
    let local_bin = m.home.join(".local/bin");
    link(&standalone, &local_bin.join("codex"));
    let prefix = m.npm_prefix("nvm", "@openai/codex", "codex", "codex-cli 0.174.0", None);
    m.record(&[&local_bin, &prefix.join("bin")], &[]);
    let rows = installs(&m.probe());
    let codex = row(&rows, "codex");
    assert_eq!(codex.command, local_bin.join("codex").display().to_string());
    assert!(
        matches!(codex.kind, InstallKind::SelfUpdating { .. }),
        "{codex:?}"
    );
    assert_eq!(codex.version_text, "codex-cli 0.167.2");
    assert_eq!(
        codex.shadowed,
        vec![prefix.join("bin/codex").display().to_string()],
        "the npm copy lower on PATH is known"
    );
    let update = update_command(codex, &m.login_path(), "0.174.0", None).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert!(
        m.log().starts_with("standalone-codex update"),
        "{}",
        m.log()
    );
    assert!(
        !m.log().contains("nvm-"),
        "the npm copy was updated: {}",
        m.log()
    );
}

/// A copy GOAT does not update that is first on PATH is never worked around by updating a copy
/// lower down (it would not change what runs); the refusal names both.
#[cfg(unix)]
#[test]
fn a_shadowing_copy_blocks_the_update_and_both_paths_are_named() {
    let m = Machine::new();
    let mystery = m.root.join("opt/tools/codex");
    exe(&mystery, &cli("mystery-codex", "codex-cli 0.167.2", &m.log));
    let prefix = m.npm_prefix("nvm", "@openai/codex", "codex", "codex-cli 0.167.2", None);
    m.record(&[mystery.parent().unwrap(), &prefix.join("bin")], &[]);
    let rows = installs(&m.probe());
    let codex = row(&rows, "codex");
    let why = update_command(codex, &m.login_path(), "0.174.0", None).unwrap_err();
    assert!(why.contains(&mystery.display().to_string()), "{why}");
    assert!(
        why.contains(&prefix.join("bin/codex").display().to_string()),
        "{why}"
    );
    assert!(why.contains("first on PATH"), "{why}");
    assert_eq!(m.log(), "");
}

#[cfg(unix)]
#[test]
fn antigravity_on_goats_managed_acp_runtime_is_not_an_agy_cli_and_is_never_run() {
    let m = Machine::new();
    let server = m
        .data
        .join("tools/antigravity-acp/linux-x64/1.5.24/agy_acp_server");
    exe(&server, &cli("acp-server", "1.5.24", &m.log));
    m.record(&[], &[("agy", &server)]);
    let rows = installs(&m.probe());
    match &row(&rows, "agy").kind {
        InstallKind::Refused(why) => assert!(why.contains("not installed as a CLI"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(m.log(), "", "the probe ran the ACP runtime");
}

#[cfg(unix)]
#[test]
fn the_provider_recorded_binary_wins_over_the_path_lookup() {
    let m = Machine::new();
    let on_path = m.home.join(".local/bin/agy");
    exe(&on_path, &cli("path-agy", "1.5.20", &m.log));
    let pinned = m.root.join("pinned/.local/bin/agy");
    exe(&pinned, &cli("pinned-agy", "1.5.22", &m.log));
    m.record(&[on_path.parent().unwrap()], &[("agy", &pinned)]);
    let rows = installs(&m.probe());
    let agy = row(&rows, "agy");
    assert_eq!(agy.command, pinned.display().to_string());
    assert_eq!(agy.version_text, "1.5.22");
    // Review P2: the provider's own binary is not the PATH winner, and nothing says it is.
    assert!(!agy.first_on_path);
    assert_eq!(agy.shadowed, vec![on_path.display().to_string()]);
}

#[cfg(unix)]
#[test]
fn a_machine_without_a_record_is_reported_as_such() {
    let m = Machine::new();
    let (code, stdout, _) = m.run(&probe_script(
        Some(&m.data.join(RECORD_FILE)),
        true,
        Some(&m.apps()),
    ));
    assert_eq!(code, 0);
    assert!(stdout.lines().any(|l| l == "REC_MISSING"));
    assert_eq!(parse_probe(&stdout).record, None);
}

/// Over SSH the script finds the record through `goat2-host status` (its `dataDir`), then runs
/// with the recorded PATH, not the SSH shell's.
#[cfg(unix)]
#[test]
fn a_remote_probe_finds_the_record_through_goat2_host_status() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    exe(&agy, &cli("agy", "1.5.22", &m.log));
    m.record(&[agy.parent().unwrap()], &[]);
    let gh = m.home.join(".local/bin/goat2-host");
    exe(
        &gh,
        &format!(
            "#!/bin/sh\n[ \"$1\" = status ] && printf '%s\\n' '{{\"running\":true,\"dataDir\":\"{}\",\"pid\":1}}'\n",
            m.data.display()
        ),
    );
    let facts = parse_probe(&m.run(&probe_script(None, false, Some(&m.apps()))).1);
    assert_eq!(
        facts.record.as_ref().map(|r| r.login_path.clone()),
        Some(m.login_path())
    );
    assert_eq!(row(&installs(&facts), "agy").version_text, "1.5.22");
}

#[cfg(unix)]
#[test]
fn a_remote_machine_without_goat_reports_no_record_but_still_shows_versions() {
    let m = Machine::new();
    let agy = m.home.join(".local/bin/agy");
    exe(&agy, &cli("agy", "1.5.22", &m.log));
    let facts = parse_probe(&m.run(&probe_script(None, false, Some(&m.apps()))).1);
    assert_eq!(facts.record, None);
    assert_eq!(row(&installs(&facts), "agy").version_text, "1.5.22");
}

#[test]
fn the_record_round_trips_and_refuses_what_a_line_cannot_hold() {
    let record = RuntimeLocations {
        login_path: "/a/bin:/usr/bin".into(),
        binaries: vec![
            ("agy".into(), "/home/u/.local/bin/agy".into()),
            ("nope".into(), "/x".into()),
            ("codex".into(), "relative/codex".into()),
        ],
    };
    let text = render_record(&record).unwrap();
    assert_eq!(
        parse_record(&text),
        Some(RuntimeLocations {
            login_path: "/a/bin:/usr/bin".into(),
            binaries: vec![("agy".into(), "/home/u/.local/bin/agy".into())],
        })
    );
    assert!(
        render_record(&RuntimeLocations {
            login_path: "/a\n/b".into(),
            binaries: vec![]
        })
        .is_err()
    );
}

#[test]
fn npm_global_prefixes_follow_goat_1() {
    assert_eq!(
        npm_global_prefix(
            "/u/.nvm/versions/node/v26/lib/node_modules/@openai/codex/bin/codex.js",
            "@openai/codex"
        )
        .as_deref(),
        Some("/u/.nvm/versions/node/v26")
    );
    // A project's dependency, not a global install.
    assert_eq!(
        npm_global_prefix(
            "/p/node_modules/x/lib/node_modules/@openai/codex/bin/codex.js",
            "@openai/codex"
        ),
        None
    );
    assert_eq!(
        npm_global_prefix(
            "/u/.local/share/mise/installs/npm-openai-codex/1/lib/node_modules/@openai/codex/x",
            "@openai/codex"
        ),
        None
    );
    assert_eq!(
        npm_global_prefix(
            "/u/.local/share/mise/installs/node/26/lib/node_modules/@openai/codex/x",
            "@openai/codex"
        )
        .as_deref(),
        Some("/u/.local/share/mise/installs/node/26")
    );
}

#[test]
fn the_desktop_shim_cli_path_is_unquoted() {
    assert_eq!(unquote_sh("'/a/b c'").as_deref(), Some("/a/b c"));
    assert_eq!(unquote_sh("'/a/it'\"'\"'s'").as_deref(), Some("/a/it's"));
    assert_eq!(unquote_sh("/a/b"), None);
}

/// Pi updates in the package the provider installer puts in (`@earendil-works/pi-coding-agent`);
/// an install of the deprecated `@mariozechner/pi-coding-agent` is refused with how to move off it.
#[cfg(unix)]
#[test]
fn pi_updates_in_its_maintained_package_and_names_the_deprecated_one() {
    let m = Machine::new();
    let prefix = m.npm_prefix(
        "nvm-v24",
        "@earendil-works/pi-coding-agent",
        "pi",
        "1.8.0",
        None,
    );
    m.record(&[&prefix.join("bin")], &[]);
    assert_eq!(
        row(&installs(&m.probe()), "pi").kind,
        InstallKind::NpmGlobal {
            prefix: prefix.display().to_string(),
            package: "@earendil-works/pi-coding-agent"
        }
    );

    let m = Machine::new();
    let prefix = m.npm_prefix("nvm-v22", DEPRECATED_PI_PACKAGE, "pi", "0.73.1", None);
    m.record(&[&prefix.join("bin")], &[]);
    match &row(&installs(&m.probe()), "pi").kind {
        InstallKind::Refused(why) => {
            assert!(
                why.contains("deprecated")
                    && why.contains("npm uninstall -g @mariozechner/pi-coding-agent"),
                "{why}"
            )
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        crate::service::fleet_latest::latest_version_source("pi"),
        crate::service::fleet_latest::LatestVersionSource::Npm("@earendil-works/pi-coding-agent")
    );
}
