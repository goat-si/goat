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

/// A reader holding the runtime record without delete sharing (a scanner, an indexer, a backup
/// tool) makes Windows refuse the rename over it with ERROR_ACCESS_DENIED; the write waits it out
/// and leaves no temporary behind (docs/design/windows-landmine-audit.md
/// atomic-rename-loses-to-scanner).
#[cfg(windows)]
#[test]
fn write_record_waits_out_a_reader_without_delete_sharing() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let record = |path: &str| RuntimeLocations {
        login_path: path.to_owned(),
        binaries: Vec::new(),
    };
    write_record(dir.path(), &record(r"C:\Windows")).unwrap();
    // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE.
    let reader = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1 | 2)
        .open(dir.path().join(RECORD_FILE))
        .unwrap();
    let release = std::thread::spawn(move || {
        // discipline-allow: test-fixed-sleep how long the stand-in reader holds the file; no fake child, nothing is read back after it
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(reader);
    });
    let written = write_record(dir.path(), &record(r"C:\Windows\System32"));
    release.join().unwrap();
    written.unwrap();
    let text = std::fs::read_to_string(dir.path().join(RECORD_FILE)).unwrap();
    assert_eq!(
        parse_record(&text).unwrap().login_path,
        r"C:\Windows\System32"
    );
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from(RECORD_FILE)]);
}

#[cfg(unix)]
pub(crate) fn exe(path: &Path, body: &str) {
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
        "sleep", "mktemp", "mkdir", "chmod", "rm", "ln", "mv", "ls", "wc",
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
        empty_version_exit_zero: false,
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
    assert!(
        matches!(&codex.kind, InstallKind::NpmGlobal { prefix: p, package: "@openai/codex", .. } if *p == prefix.display().to_string()),
        "{:?}",
        codex.kind
    );
    let update = update_command(codex, &m.login_path(), "0.168.0", None).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert_eq!(
        m.log(),
        format!(
            "nvm-v26-npm install -g --prefix {p} --include=optional --allow-scripts=@openai/codex @openai/codex@0.168.0 PATH1={p}/bin\n",
            p = prefix.display()
        )
    );
}

/// #4746: a user ~/.npmrc prefix= makes `<prefix>/bin/npm prefix -g` report another folder; the
/// update still goes to the prefix the binary lives in, because it passes --prefix explicitly.
#[cfg(unix)]
#[test]
fn an_npm_prefix_whose_npm_reports_another_prefix_updates_in_place_with_explicit_prefix() {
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
    let rows = installs(&m.probe());
    let update = update_command(row(&rows, "codex"), &m.login_path(), "0.168.0", None).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert_eq!(
        m.log(),
        format!(
            "node-npm install -g --prefix {p} --include=optional --allow-scripts=@openai/codex @openai/codex@0.168.0 PATH1={p}/bin\n",
            p = prefix.display()
        )
    );
}

/// #4746: `npm install -g --prefix ~/.local` leaves no ~/.local/bin/npm; the npm on the login PATH
/// updates that prefix with --prefix when this user can write it, and is refused when not.
#[cfg(unix)]
#[test]
fn a_prefix_without_its_own_npm_updates_with_the_path_npm_when_writable() {
    use std::os::unix::fs::PermissionsExt;
    let m = Machine::new();
    let prefix = m.npm_prefix("dot-local", "@openai/codex", "codex", "0.167.0", None);
    std::fs::remove_file(prefix.join("bin/npm")).unwrap();
    let sys = m.root.join("usr-bin");
    // Like any npm it answers `prefix -g` (the probe asks it where OpenCodex's npm globals are).
    exe(
        &sys.join("npm"),
        &format!(
            "#!/bin/sh\nif [ \"$1 $2\" = \"prefix -g\" ]; then echo /usr/local; exit 0; fi\necho \"path-npm $*\" >> '{}'\n",
            m.log.display()
        ),
    );
    m.record(&[&prefix.join("bin"), &sys], &[]);
    let rows = installs(&m.probe());
    let codex = row(&rows, "codex");
    let update = update_command(codex, &m.login_path(), "0.168.0", None).unwrap();
    assert!(update.label.contains("login PATH"), "{}", update.label);
    assert_eq!(m.run(&update.script).0, 0);
    assert_eq!(
        m.log(),
        format!(
            "path-npm install -g --prefix {} --include=optional --allow-scripts=@openai/codex @openai/codex@0.168.0\n",
            prefix.display()
        )
    );

    let modules = prefix.join("lib/node_modules");
    std::fs::set_permissions(&modules, std::fs::Permissions::from_mode(0o555)).unwrap();
    let refused = row(&installs(&m.probe()), "codex").kind.clone();
    std::fs::set_permissions(&modules, std::fs::Permissions::from_mode(0o755)).unwrap();
    match refused {
        InstallKind::Refused(why) => assert!(why.contains("cannot write"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// A Bun global package (`~/.bun/install/global/node_modules/<pkg>`, #4747) with a fake bun that
/// logs and, like bun, refuses to link over an existing file in `$BUN_INSTALL/bin` (EEXIST)
/// unless `fail` is set, when it fails without linking.
#[cfg(unix)]
fn fake_bun(m: &Machine, fail: bool) {
    let global = m.home.join(".bun/install/global/node_modules/opencode-ai");
    exe(
        &m.home.join(".bun/bin/bun"),
        &format!(
            "#!/bin/sh\necho \"bun $* BUN_INSTALL=$BUN_INSTALL\" >> '{log}'\n\
             {fail}\
             if [ -e \"$BUN_INSTALL/bin/opencode\" ] || [ -L \"$BUN_INSTALL/bin/opencode\" ]; then\n\
               t=$(readlink \"$BUN_INSTALL/bin/opencode\")\n\
               case \"$t\" in ../install/global/*) ;; *) echo 'error: failed to link opencode-ai: EEXIST' >&2; exit 1 ;; esac\n\
             fi\n\
             mkdir -p '{global}/bin'\n\
             printf '#!/bin/sh\\necho 1.0.2\\n' > '{global}/bin/opencode'; chmod 755 '{global}/bin/opencode'\n\
             printf '{{\"name\":\"opencode-ai\",\"version\":\"1.0.2\"}}' > '{global}/package.json'\n\
             rm -f \"$BUN_INSTALL/bin/opencode\"; ln -s ../install/global/node_modules/opencode-ai/bin/opencode \"$BUN_INSTALL/bin/opencode\"\n",
            log = m.log.display(),
            global = global.display(),
            fail = if fail { "exit 7\n" } else { "" },
        ),
    );
}

#[cfg(unix)]
#[test]
fn a_bun_global_install_updates_with_bun_add() {
    let m = Machine::new();
    let entry = m
        .home
        .join(".bun/install/global/node_modules/opencode-ai/bin/opencode");
    exe(&entry, &cli("bun-opencode", "1.0.1", &m.log));
    std::fs::write(
        m.home
            .join(".bun/install/global/node_modules/opencode-ai/package.json"),
        "{\n  \"name\": \"opencode-ai\",\n  \"version\": \"1.0.1\"\n}\n",
    )
    .unwrap();
    let bun_bin = m.home.join(".bun/bin");
    std::fs::create_dir_all(&bun_bin).unwrap();
    std::os::unix::fs::symlink(
        "../install/global/node_modules/opencode-ai/bin/opencode",
        bun_bin.join("opencode"),
    )
    .unwrap();
    fake_bun(&m, false);
    m.record(&[&bun_bin], &[]);
    let rows = installs(&m.probe());
    let opencode = row(&rows, "opencode");
    let update = update_command(opencode, &m.login_path(), "1.0.2", None).unwrap();
    let (code, _, err) = m.run(&update.script);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        m.log(),
        format!(
            "bun add -g opencode-ai@latest BUN_INSTALL={}\n",
            m.home.join(".bun").display()
        )
    );
}

/// #4747: the legacy `~/.bun/bin/opencode -> ../../node_modules/opencode-ai/...` link makes
/// `bun add -g` fail with EEXIST; GOAT moves it aside for the update and puts it back when bun fails.
#[cfg(unix)]
#[test]
fn a_legacy_bun_link_is_relinked_and_restored_when_bun_fails() {
    for fail in [false, true] {
        let m = Machine::new();
        let entry = m.home.join("node_modules/opencode-ai/bin/opencode");
        exe(&entry, &cli("legacy-opencode", "1.0.1", &m.log));
        std::fs::write(
            m.home.join("node_modules/opencode-ai/package.json"),
            "{\"name\":\"opencode-ai\",\"version\":\"1.0.1\"}",
        )
        .unwrap();
        let bun_bin = m.home.join(".bun/bin");
        std::fs::create_dir_all(&bun_bin).unwrap();
        let legacy = "../../node_modules/opencode-ai/bin/opencode";
        std::os::unix::fs::symlink(legacy, bun_bin.join("opencode")).unwrap();
        fake_bun(&m, fail);
        m.record(&[&bun_bin], &[]);
        let rows = installs(&m.probe());
        let opencode = row(&rows, "opencode");
        let update = update_command(opencode, &m.login_path(), "1.0.2", None)
            .unwrap_or_else(|why| panic!("{why}"));
        let (code, _, err) = m.run(&update.script);
        let now = std::fs::read_link(bun_bin.join("opencode")).unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(&bun_bin)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("goat-aside"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        if fail {
            assert_eq!(code, 7, "{err}");
            assert_eq!(now, Path::new(legacy));
        } else {
            assert_eq!(code, 0, "{err}");
            assert_eq!(
                now,
                Path::new("../install/global/node_modules/opencode-ai/bin/opencode")
            );
        }
    }
}

/// #4749: the Cursor IDE launcher (`~/.local/bin/cursor` without the IDE) is no runtime row; the
/// standalone agent CLI (`agent`, or only `cursor-agent` on older installs) is, and updates itself.
#[cfg(unix)]
#[test]
fn cursor_is_the_standalone_agent_cli_never_the_ide_launcher() {
    let m = Machine::new();
    let local_bin = m.home.join(".local/bin");
    exe(
        &local_bin.join("cursor"),
        "#!/bin/sh\necho \"Error: No Cursor IDE installation found. Use 'cursor agent' or 'agent' to run the agent.\"\nexit 1\n",
    );
    m.record(&[&local_bin], &[]);
    assert!(
        installs(&m.probe()).iter().all(|r| r.row != "cursor"),
        "the IDE launcher became a row"
    );

    let agent = m
        .home
        .join(".local/share/cursor-agent/versions/2026.12.04-3564be9/cursor-agent");
    exe(&agent, &cli("cursor-agent", "2026.12.04-3564be9", &m.log));
    link(&agent, &local_bin.join("cursor-agent"));
    let rows = installs(&m.probe());
    let cursor = row(&rows, "cursor");
    assert_eq!(
        cursor.command,
        local_bin.join("cursor-agent").display().to_string()
    );
    assert_eq!(cursor.version_text, "2026.12.04-3564be9");
    assert_eq!(cursor.refusal(), None);

    link(&agent, &local_bin.join("agent"));
    let rows = installs(&m.probe());
    let cursor = row(&rows, "cursor");
    assert_eq!(
        cursor.command,
        local_bin.join("agent").display().to_string()
    );
    let update = update_command(cursor, &m.login_path(), "2026.12.05-aaaaaaa", None).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert!(m.log().starts_with("cursor-agent update "), "{}", m.log());
}

/// #4748: Claude Code's native update through a dead loopback proxy from its settings fails; one
/// retry with an empty, temporary CLAUDE_CONFIG_DIR and no proxy variables gets through, and the
/// person's ~/.claude is left as it was.
#[cfg(unix)]
#[test]
fn a_claude_update_refused_by_a_loopback_proxy_retries_direct_with_a_scratch_config() {
    let m = Machine::new();
    let settings = m.home.join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let original = "{\"env\":{\"HTTPS_PROXY\":\"http://127.0.0.1:10200\"}}";
    std::fs::write(&settings, original).unwrap();
    let native = m.home.join(".local/share/claude/versions/2.0.0");
    exe(
        &native,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.0.0 (Claude Code)'; exit 0; fi\n\
             if [ -z \"$CLAUDE_CONFIG_DIR\" ] || [ -n \"$HTTPS_PROXY\" ]; then\n\
               echo 'Failed to fetch version from https://downloads.claude.ai/claude-code-releases/latest after 3 attempt(s): connect ECONNREFUSED 127.0.0.1:10200' >&2; exit 1\n\
             fi\n\
             echo \"claude $* config-files=$(ls -A \"$CLAUDE_CONFIG_DIR\" | wc -l | tr -d ' ')\" >> '{}'\n",
            m.log.display()
        ),
    );
    let local_bin = m.home.join(".local/bin");
    link(&native, &local_bin.join("claude"));
    m.record(&[&local_bin], &[]);
    let rows = installs(&m.probe());
    let claude = row(&rows, "claude");
    let update = update_command(claude, &m.login_path(), "2.0.1", None).unwrap();
    let (code, _, err) = m.run(&update.script);
    assert_eq!(code, 1);
    assert_eq!(loopback_refused(&err).as_deref(), Some("127.0.0.1:10200"));
    let retry = claude_direct_retry(claude, &m.login_path()).unwrap();
    let scratch = m.root.join("tmp");
    std::fs::create_dir_all(&scratch).unwrap();
    let out = Command::new("sh")
        .arg("-c")
        .arg(&retry.script)
        .env("HOME", &m.home)
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", &scratch)
        .env("HTTPS_PROXY", "http://127.0.0.1:10200")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(m.log(), "claude update config-files=0\n");
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);
}

#[test]
fn only_a_refused_loopback_proxy_counts() {
    for (text, want) in [
        (
            "connect ECONNREFUSED 127.0.0.1:10200",
            Some("127.0.0.1:10200"),
        ),
        ("connect ECONNREFUSED 127.8.0.3:80.", Some("127.8.0.3:80")),
        ("ECONNREFUSED localhost:8080", Some("localhost:8080")),
        ("ECONNREFUSED [::1]:3128", Some("[::1]:3128")),
        ("ECONNREFUSED ::1:3128", Some("::1:3128")),
        ("connect ECONNREFUSED 10.0.0.5:3128", None),
        ("ETIMEDOUT 127.0.0.1:10200", None),
    ] {
        assert_eq!(loopback_refused(text).as_deref(), want, "{text}");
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
/// an install of the deprecated `@mariozechner/pi-coding-agent` moves to it in the same prefix with
/// the same npm (#4751), and gets the old package back when the new one fails to install.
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
    assert!(matches!(
        row(&installs(&m.probe()), "pi").kind,
        InstallKind::NpmGlobal {
            package: "@earendil-works/pi-coding-agent",
            ..
        }
    ));

    for fail in [false, true] {
        let m = Machine::new();
        let prefix = m.npm_prefix("nvm-v22", DEPRECATED_PI_PACKAGE, "pi", "0.73.1", None);
        if fail {
            exe(
                &prefix.join("bin/npm"),
                &format!(
                    "#!/bin/sh\nif [ \"$1 $2\" = \"prefix -g\" ]; then echo '{}'; exit 0; fi\n\
                     echo \"npm $*\" >> '{}'\n\
                     case \"$*\" in *@earendil-works/pi-coding-agent@*) exit 9 ;; esac\n",
                    prefix.display(),
                    m.log.display()
                ),
            );
        }
        m.record(&[&prefix.join("bin")], &[]);
        let rows = installs(&m.probe());
        let pi = row(&rows, "pi");
        let update = update_command(pi, &m.login_path(), "1.8.0", None)
            .unwrap_or_else(|why| panic!("{why}"));
        assert!(
            update
                .label
                .contains("npm uninstall -g @mariozechner/pi-coding-agent"),
            "{}",
            update.label
        );
        let (code, _, err) = m.run(&update.script);
        let p = prefix.display();
        if fail {
            assert_eq!(code, 9, "{err}");
            assert!(
                err.contains("putting @mariozechner/pi-coding-agent@0.73.1 back"),
                "{err}"
            );
            assert_eq!(
                m.log(),
                format!(
                    "npm uninstall -g --prefix {p} @mariozechner/pi-coding-agent\n\
                     npm install -g --prefix {p} --include=optional --allow-scripts=@earendil-works/pi-coding-agent @earendil-works/pi-coding-agent@1.8.0\n\
                     npm install -g --prefix {p} --include=optional @mariozechner/pi-coding-agent@0.73.1\n"
                )
            );
        } else {
            assert_eq!(code, 0, "{err}");
            assert_eq!(
                m.log(),
                format!(
                    "nvm-v22-npm uninstall -g --prefix {p} @mariozechner/pi-coding-agent PATH1={p}/bin\n\
                     nvm-v22-npm install -g --prefix {p} --include=optional --allow-scripts=@earendil-works/pi-coding-agent @earendil-works/pi-coding-agent@1.8.0 PATH1={p}/bin\n"
                )
            );
        }
    }
    assert_eq!(
        crate::service::fleet_latest::latest_version_source("pi"),
        crate::service::fleet_latest::LatestVersionSource::Npm("@earendil-works/pi-coding-agent")
    );
}

// ---------------------------------------------------------------------------------------------
// #4770: managers, pnpm wrappers, Homebrew npm, grok and omo
// ---------------------------------------------------------------------------------------------

/// A POSIX candidate at `real`; with `npm_prefix`, that prefix's own npm answers with it.
fn posix(runtime: &str, real: &str, npm_prefix: Option<&str>) -> InstallKind {
    let cand = Candidate {
        runtime: runtime.to_owned(),
        source: Source::Path,
        command: "/u/bin/cli".to_owned(),
        real: real.to_owned(),
        version_text: String::new(),
        npm: npm_prefix.map(|prefix| NpmFacts {
            prefix: prefix.to_owned(),
            npm_present: true,
            reported_prefix: prefix.to_owned(),
            node: None,
            npm_cli: None,
            path_npm: None,
            writable: true,
        }),
        desktop_cli: None,
        link_child: None,
        bun: None,
        vite_plus: None,
        brew: None,
        empty_version_exit_zero: false,
        writable: None,
        windows: false,
    };
    classify(runtime, &cand)
}

#[track_caller]
fn refused_by(kind: InstallKind, word: &str) {
    match kind {
        InstallKind::Refused(why) | InstallKind::OtherProgram(why) => {
            assert!(why.contains(word), "{why}")
        }
        other => panic!("refused naming {word}: {other:?}"),
    }
}

/// Homebrew formulae, Nix, Volta images, app bundles and asdf/mise tools keep npm-shaped
/// `lib/node_modules` folders whose npm is not how they update; other managers are named too.
#[test]
fn a_managers_npm_shaped_layout_is_that_managers_before_npm() {
    for (runtime, real, prefix, word) in [
        (
            "codex",
            "/opt/homebrew/Cellar/codex/0.5.0/libexec/lib/node_modules/@openai/codex/bin/codex.js",
            Some("/opt/homebrew/Cellar/codex/0.5.0/libexec"),
            "Homebrew",
        ),
        (
            OPENCODEX,
            "/opt/homebrew/Cellar/opencodex/2.100.12/libexec/lib/node_modules/@bitkyc08/opencodex/bin/ocx.mjs",
            Some("/opt/homebrew/Cellar/opencodex/2.100.12/libexec"),
            "Homebrew",
        ),
        (
            "codex",
            "/nix/store/abc-codex-0.5.0/lib/node_modules/@openai/codex/bin/codex.js",
            Some("/nix/store/abc-codex-0.5.0"),
            "Nix",
        ),
        (
            "claude",
            "/u/.volta/tools/image/packages/@anthropic-ai/claude-code/lib/node_modules/@anthropic-ai/claude-code/cli.js",
            Some("/u/.volta/tools/image/packages/@anthropic-ai/claude-code"),
            "Volta",
        ),
        (
            "codex",
            "/Applications/Tool.app/Contents/Resources/lib/node_modules/@openai/codex/bin/codex.js",
            Some("/Applications/Tool.app/Contents/Resources"),
            "Tool.app",
        ),
        (
            "pi",
            "/u/.local/share/mise/installs/npm-pi/1/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js",
            Some("/u/.local/share/mise/installs/npm-pi/1"),
            "mise",
        ),
        (
            "codex",
            "/u/.asdf/installs/codex/0.5.0/lib/node_modules/@openai/codex/bin/codex.js",
            Some("/u/.asdf/installs/codex/0.5.0"),
            "asdf",
        ),
        ("codex", "/u/.nodenv/shims/codex", None, "nodenv"),
        ("codex", "/u/.vite-plus/bin/codex", None, "Vite+"),
        (
            "codex",
            "/u/.config/yarn/global/node_modules/@openai/codex/bin/codex.js",
            None,
            "yarn global",
        ),
        ("codex", "/u/.cargo/bin/codex", None, "cargo"),
        (
            "codex",
            "/u/.local/share/uv/tools/codex/bin/codex",
            None,
            "uv tool",
        ),
        (
            "codex",
            "/u/.local/share/pipx/venvs/codex/bin/codex",
            None,
            "pipx",
        ),
    ] {
        refused_by(posix(runtime, real, prefix), word);
    }
    // A Node that mise, asdf or nvm installed keeps its npm globals.
    for prefix in [
        "/u/.local/share/mise/installs/node/22",
        "/u/.asdf/installs/nodejs/22.1.0",
        "/u/.nvm/versions/node/v22",
    ] {
        let real = format!("{prefix}/lib/node_modules/@openai/codex/bin/codex.js");
        assert!(
            matches!(posix("codex", &real, Some(prefix)), InstallKind::NpmGlobal { prefix: p, .. } if p == prefix),
            "{prefix}"
        );
    }
}

#[test]
fn grok_and_omo_are_runtimes_with_their_own_installs() {
    assert_eq!(runtime_for_driver("grok"), Some("grok"));
    assert_eq!(runtime_for_driver("omo"), Some("omo"));
    assert_eq!(program_of("grok"), Some("grok"));
    assert_eq!(program_of("omo"), Some("omo"));
    for (runtime, package) in [("grok", "@xai-official/grok"), ("omo", "omo-ai")] {
        let real = format!("/u/.nvm/versions/node/v22/lib/node_modules/{package}/bin/cli.js");
        assert!(
            matches!(
                posix(runtime, &real, Some("/u/.nvm/versions/node/v22")),
                InstallKind::NpmGlobal { package: p, .. } if p == package
            ),
            "{runtime}"
        );
    }
    assert_eq!(
        posix("grok", "/u/.grok/downloads/grok-1.0.96", None),
        InstallKind::native(&["update"])
    );
    assert_eq!(
        posix("omo", "/u/.local/bin/omo", None),
        InstallKind::native(&["update"])
    );
    // xAI's installer also links `agent` to Grok: that is not Cursor Agent.
    refused_by(
        posix("cursor", "/u/.grok/downloads/grok-1.0.96", None),
        "Grok's CLI",
    );
}

/// cmd-shim's POSIX wrapper as pnpm 10 writes it ($0 resolved through links, a branch per node).
#[cfg(unix)]
fn pnpm_wrapper(target: &str) -> String {
    r#"#!/bin/sh
# Resolve $0 through symlinks so basedir is the shim's real directory.
link="$0"
while [ -h "$link" ]; do
  next=$(readlink "$link")
  case "$next" in /*) link="$next" ;; *) link="${link%/*}/$next" ;; esac
done
basedir=$(echo "$link" | command -p sed -e 's,\\,/,g')
basedir="${basedir%/*}"
basedir_win="$basedir"
case `uname` in
    *CYGWIN*) basedir_win=`cygpath -w "$basedir"`;;
esac

if [ -z "$NODE_PATH" ]; then
  export NODE_PATH="/x/node_modules"
else
  export NODE_PATH="/x/node_modules:$NODE_PATH"
fi
if [ -n "$exe" ] && [ -x "$basedir/node.exe" ]; then
  exec "$basedir/node.exe"  "$basedir_win/TARGET" "$@"
elif [ -x "$basedir/node" ]; then
  exec "$basedir/node"  "$basedir/TARGET" "$@"
else
  exec node  "$basedir/TARGET" "$@"
fi
"#
    .replace("TARGET", target)
}

/// The older wrapper (pnpm 9: `basedir=$(dirname "$0")`, two branches).
#[cfg(unix)]
fn pnpm9_wrapper(target: &str, other: &str) -> String {
    r#"#!/bin/sh
basedir=$(dirname "$(echo "$0" | sed -e 's,\\,/,g')")

case `uname` in
    *CYGWIN*) basedir=`cygpath -w "$basedir"`;;
esac

if [ -x "$basedir/node" ]; then
  exec "$basedir/node"  "$basedir/TARGET" "$@"
else
  exec node  "$basedir/OTHER" "$@"
fi
"#
    .replace("TARGET", target)
    .replace("OTHER", other)
}

/// #4770: `pnpm add -g` writes wrapper scripts (no links) into `PNPM_HOME`; their real path is the
/// package they start, so a pnpm OpenCodex updates through ocx and other CLIs name pnpm.
#[cfg(unix)]
#[test]
fn pnpm_global_wrapper_scripts_are_classified_by_the_package_they_start() {
    let m = Machine::new();
    let mac = m.home.join("Library/pnpm");
    let ocx_target =
        "global/5/.pnpm/@bitkyc08+opencodex@2.100.12/node_modules/@bitkyc08/opencodex/bin/ocx.mjs";
    exe(&mac.join(ocx_target), "#!/usr/bin/env node\n");
    exe(&mac.join("ocx"), &pnpm_wrapper(ocx_target));
    let linux = m.home.join(".local/share/pnpm");
    let codex_target = "global/5/node_modules/@openai/codex/bin/codex.js";
    exe(&linux.join(codex_target), "#!/usr/bin/env node\n");
    exe(
        &linux.join("codex"),
        &pnpm9_wrapper(codex_target, codex_target),
    );
    // Branches that start different files: the wrapper is not followed.
    let claude_target = "global/5/node_modules/@anthropic-ai/claude-code/cli.js";
    exe(&linux.join(claude_target), "#!/usr/bin/env node\n");
    exe(
        &linux.join("claude"),
        &pnpm9_wrapper(claude_target, "global/5/node_modules/other/cli.js"),
    );
    // A conditional wrapper that may start another program, and one that sets basedir itself, are
    // not cmd-shim's: their npm-looking branch does not make them that package.
    let pi_target = "global/5/node_modules/@earendil-works/pi-coding-agent/dist/cli.js";
    exe(&linux.join(pi_target), "#!/usr/bin/env node\n");
    exe(
        &linux.join("pi"),
        &pnpm9_wrapper(pi_target, pi_target).replace(
            "else\n",
            "elif [ -x /opt/pi/bin/pi ]; then\n  exec /opt/pi/bin/pi \"$@\"\nelse\n",
        ),
    );
    let opencode_target = "global/5/node_modules/opencode-ai/bin/opencode";
    exe(&linux.join(opencode_target), "#!/usr/bin/env node\n");
    exe(
        &linux.join("opencode"),
        &pnpm9_wrapper(opencode_target, opencode_target)
            .replace("\ncase ", "\nbasedir=/srv/elsewhere\ncase "),
    );
    // An exec inside an inline conditional may start another program.
    let omo_target = "global/5/node_modules/omo-ai/bin/omo.js";
    exe(&linux.join(omo_target), "#!/usr/bin/env node\n");
    exe(
        &linux.join("omo"),
        &pnpm9_wrapper(omo_target, omo_target).replace(
            "\nif [ -x",
            "\nif [ -x /opt/omo/bin/omo ]; then exec /opt/omo/bin/omo \"$@\"; fi\nif [ -x",
        ),
    );
    m.record(&[&mac, &linux], &[]);
    let rows = installs(&m.probe());
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(ocx.command, mac.join("ocx").display().to_string());
    assert_eq!(ocx.real, mac.join(ocx_target).display().to_string());
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexPackage {
            installer: "pnpm",
            npm_prefix: None
        }
    );
    let codex = row(&rows, "codex");
    assert_eq!(codex.real, linux.join(codex_target).display().to_string());
    refused_by(codex.kind.clone(), "installed with pnpm");
    let claude = row(&rows, "claude");
    assert_eq!(claude.real, linux.join("claude").display().to_string());
    refused_by(claude.kind.clone(), "installed with pnpm");
    for name in ["pi", "opencode", "omo"] {
        let install = row(&rows, name);
        assert_eq!(
            install.real,
            linux.join(name).display().to_string(),
            "{name}"
        );
        refused_by(install.kind.clone(), "installed with pnpm");
    }
}

/// #4770: Homebrew's npm lives in the Cellar, but its global prefix is Homebrew's own; OpenCodex
/// there is found beside OpenCodex Desktop through `npm prefix -g`.
#[cfg(unix)]
#[test]
fn opencodex_beside_desktop_is_found_through_homebrews_npm_prefix() {
    let m = Machine::new();
    let shim = m.desktop("2.100.12");
    let brew = m.root.join("homebrew");
    let pkg = brew.join("lib/node_modules").join(OPENCODEX_PACKAGE);
    exe(
        &pkg.join("bin/ocx.mjs"),
        &cli("brew-ocx", "opencodex 2.100.12", &m.log),
    );
    std::fs::write(
        pkg.join("package.json"),
        format!("{{\"name\":\"{OPENCODEX_PACKAGE}\",\"version\":\"2.100.12\"}}"),
    )
    .unwrap();
    link(&pkg.join("bin/ocx.mjs"), &brew.join("bin/ocx"));
    let npm_cli = brew.join("Cellar/node/25.2.1/lib/node_modules/npm/bin/npm-cli.js");
    exe(
        &npm_cli,
        &format!(
            "#!/bin/sh\nif [ \"$1 $2\" = \"prefix -g\" ]; then echo '{}'; exit 0; fi\nexit 1\n",
            brew.display()
        ),
    );
    link(&npm_cli, &brew.join("bin/npm"));
    m.record(&[shim.parent().unwrap(), &brew.join("bin")], &[]);
    let rows = installs(&m.probe());
    let cli_row = row(&rows, OPENCODEX);
    assert_eq!(cli_row.command, brew.join("bin/ocx").display().to_string());
    assert_eq!(
        cli_row.kind,
        InstallKind::OpenCodexPackage {
            installer: "npm",
            npm_prefix: Some(brew.display().to_string())
        }
    );
    assert_eq!(
        row(&rows, OPENCODEX_DESKTOP).command,
        shim.display().to_string()
    );
}

/// A planted OpenCodex Remote Link agent (`ocx-child`): `--version` prints its link protocol
/// version, `status --json` answers as OpenCodex native/ocx-child/src/cli.rs cmd_status does
/// (pretty JSON over several lines), anything else is logged.
#[cfg(unix)]
pub(crate) fn link_child_cli(log: &Path, role: &str, running: bool) -> String {
    format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'opencodex 2.98.0'; exit 0; fi\n\
         if [ \"$1 $2\" = 'status --json' ]; then cat <<'EOF'\n\
{{\n  \"schemaVersion\": 1,\n  \"ephemeralChild\": true,\n  \"runtimeRole\": \"{role}\",\n  \"proxy\": {{\n    \"running\": {running},\n    \"pid\": 4242,\n    \"health\": {{\n      \"ok\": {running},\n      \"url\": \"http://127.0.0.1:10100/healthz\"\n    }}\n  }},\n  \"listen\": {{\n    \"port\": 10100,\n    \"hostname\": \"127.0.0.1\"\n  }},\n  \"connection\": {{\n    \"state\": \"connected\",\n    \"link\": {{\n      \"linkId\": \"lnk_1\",\n      \"tunnelPort\": 61234\n    }}\n  }}\n}}\nEOF\nexit 0; fi\n\
         echo \"ocx-child $*\" >> '{}'\nexit 1\n",
        log.display()
    )
}

/// cc-01/03/04/05 (2026-12-10): a machine linked through OpenCodex Remote Link's ephemeral Child has
/// no `ocx` anywhere, only the `ocx-child` its Home planted in ~/.cache/opencodex/bin. GOAT shows
/// it, with its attachment and proxy from `ocx-child status --json`, and never updates it.
#[cfg(unix)]
#[test]
fn a_planted_ocx_child_is_shown_as_the_link_homes_agent_and_never_updated() {
    let m = Machine::new();
    let child = m.home.join(".cache/opencodex/bin/ocx-child");
    exe(&child, &link_child_cli(&m.log, "client", true));
    m.record(&[], &[]);
    let rows = installs(&m.probe());
    assert_eq!(rows.len(), 1, "{rows:#?}");
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(ocx.command, child.display().to_string());
    assert_eq!(ocx.version_text, "opencodex 2.98.0");
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexLinkChild(LinkChildStatus {
            attached: Some(true),
            running: Some(true),
            port: Some(10100),
        })
    );
    let why = ocx
        .refusal()
        .expect("a link agent is never updated by GOAT");
    assert!(why.contains("ocx-child"), "{why}");
    assert!(why.contains("port 10100"), "{why}");
    assert_eq!(
        update_command(ocx, &m.login_path(), "2.100.14", None),
        Err(why)
    );
    assert_eq!(m.log(), "", "the probe ran more than --version and status");
}

/// A copy placed by hand in ~/.local/bin wins over the planted one (OpenCodex tries it first),
/// a detached agent says so, and a full OpenCodex install keeps the row: the cached agent beside
/// it is not what runs.
#[cfg(unix)]
#[test]
fn a_hand_placed_or_detached_ocx_child_is_read_and_a_full_install_wins() {
    let m = Machine::new();
    let placed = m.home.join(".local/bin/ocx-child");
    exe(&placed, &link_child_cli(&m.log, "standalone", false));
    exe(
        &m.home.join(".cache/opencodex/bin/ocx-child"),
        &link_child_cli(&m.log, "client", true),
    );
    m.record(&[], &[]);
    let rows = installs(&m.probe());
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(ocx.command, placed.display().to_string());
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexLinkChild(LinkChildStatus {
            attached: Some(false),
            running: Some(false),
            port: Some(10100),
        })
    );
    assert!(ocx.refusal().unwrap().contains("not attached"), "{ocx:?}");

    let prefix = m.npm_prefix("node", OPENCODEX_PACKAGE, "ocx", "2.100.12", None);
    m.record(&[&prefix.join("bin")], &[]);
    let rows = installs(&m.probe());
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert!(
        matches!(
            row(&rows, OPENCODEX).kind,
            InstallKind::OpenCodexPackage {
                installer: "npm",
                ..
            }
        ),
        "{rows:#?}"
    );
    assert_eq!(m.log(), "");
}

/// An `ocx-child` that cannot answer `status` is still the link agent, with nothing known about it.
#[test]
fn an_ocx_child_without_a_readable_status_is_still_the_link_agent() {
    let facts = parse_probe(
        "REC_MISSING\nCAND\topencodex\tchild\t/h/.cache/opencodex/bin/ocx-child\t/h/.cache/opencodex/bin/ocx-child\topencodex 2.98.0\nCHILD\t/h/.cache/opencodex/bin/ocx-child\tnot json\n",
    );
    let rows = installs(&facts);
    let ocx = rows
        .iter()
        .find(|r| r.row == OPENCODEX)
        .expect("an OpenCodex row");
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexLinkChild(LinkChildStatus::default())
    );
    assert!(ocx.refusal().unwrap().contains("ocx-child"));
}

/// An `ocx-child` whose `status` never answers holds the probe for its bound only, and is still the
/// link agent, with nothing known about it. Whether the agent started before the bound fired does
/// not matter: either way its status is unknown.
#[cfg(unix)]
#[test]
fn a_hanging_ocx_child_status_does_not_hold_the_probe() {
    let m = Machine::new();
    exe(
        &m.home.join(".cache/opencodex/bin/ocx-child"),
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'opencodex 2.98.0'; exit 0; fi\nexec sleep 60\n",
    );
    m.record(&[], &[]);
    let started = std::time::Instant::now();
    let rows = installs(&m.probe());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "the probe waited {:?}",
        started.elapsed()
    );
    assert_eq!(
        row(&rows, OPENCODEX).kind,
        InstallKind::OpenCodexLinkChild(LinkChildStatus::default())
    );
}

#[cfg(unix)]
#[test]
fn broken_path_shim_uses_later_working_runtime() {
    let m = Machine::new();
    let first = m.root.join("first");
    let second = m.root.join("second");
    exe(&first.join("pi"), "#!/bin/sh\nexit 1\n");
    exe(&second.join("pi"), &cli("pi", "1.2.3", &m.log));
    m.record(&[&first, &second], &[]);
    let facts = m.probe();
    let rows = installs(&facts);
    let row = rows.iter().find(|r| r.runtime == "pi").unwrap();
    assert_eq!(row.command, second.join("pi").display().to_string());
    assert!(
        row.shadowed
            .iter()
            .any(|p| p == &first.join("pi").display().to_string())
    );
}

#[test]
fn root_owned_npm_prefix_is_refused_even_with_own_npm() {
    let facts = parse_probe(
        "CAND\tcodex\tpath\t/usr/bin/codex\t/usr/lib/node_modules/@openai/codex/bin/codex.js\t0.177.0\nNPM\t/usr/bin/codex\t/usr\t1\t/usr\t/usr/bin/npm\t0\n",
    );
    let row = installs(&facts)
        .into_iter()
        .find(|r| r.runtime == "codex")
        .unwrap();
    let why = row.refusal().expect("root owned prefix must be refused");
    assert!(
        why.contains("/usr") && why.contains("EACCES") && why.contains("sudo"),
        "{why}"
    );
}

#[test]
fn parsed_next_candidate_keeps_installer_facts_and_shadows_broken_path() {
    let facts = parse_probe(
        "CAND\tcodex\tpath\t/a/codex\t/a/codex\t\nALSO\tcodex\t/b/codex\t/b/lib/node_modules/@openai/codex/bin/codex.js\nCAND\tcodex\tnext\t/b/codex\t/b/lib/node_modules/@openai/codex/bin/codex.js\t0.177.0\nNPM\t/b/codex\t/b\t1\t/b\t/b/bin/npm\t1\n",
    );
    let row = installs(&facts)
        .into_iter()
        .find(|r| r.runtime == "codex")
        .unwrap();
    assert_eq!(row.command, "/b/codex");
    assert_eq!(row.version_text, "0.177.0");
    assert_eq!(row.shadowed, ["/a/codex"]);
    assert!(matches!(row.kind, InstallKind::NpmGlobal { .. }));
}

/// macmini-cf 2026-12-16: Vite+ keeps its tools under the XDG data folder
/// (`~/.local/share/vite-plus/`), its globals in its own Node's npm-shaped `js_runtime` prefix
/// (tracked in `vite-plus/bins/<tool>.json`). That is Vite+'s install, never a plain npm global.
#[test]
fn vite_plus_under_the_xdg_data_folder_is_managed_by_vite_plus() {
    let prefix = "/u/.local/share/vite-plus/js_runtime/node/26.14.0";
    refused_by(
        posix(
            "codex",
            &format!("{prefix}/lib/node_modules/@openai/codex/bin/codex.js"),
            Some(prefix),
        ),
        "Vite+",
    );
    refused_by(
        posix(
            "pi",
            &format!("{prefix}/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js"),
            Some(prefix),
        ),
        "Vite+",
    );
    refused_by(
        posix("codex", "/u/.local/share/vite-plus/bin/codex", None),
        "Vite+",
    );
}

/// lidge: the refusal says who cannot write the prefix (this user), not the runtime.
#[test]
fn an_unwritable_prefix_refusal_names_this_user() {
    let facts = parse_probe(
        "CAND\tcodex\tpath\t/usr/bin/codex\t/usr/lib/node_modules/@openai/codex/bin/codex.js\t0.177.0\nNPM\t/usr/bin/codex\t/usr\t1\t/usr\t/usr/bin/npm\t0\n",
    );
    let row = installs(&facts)
        .into_iter()
        .find(|r| r.runtime == "codex")
        .unwrap();
    let why = row.refusal().unwrap();
    assert!(why.contains("this user cannot write /usr"), "{why}");
}

/// Gap 2 (macmini & mac-studio): Vite+-managed CLIs under ~/.vite-plus or ~/.local/share/vite-plus
/// update via `vp install -g <pkg>@latest` when `vp` is installed.
#[cfg(unix)]
#[test]
fn vite_plus_global_cli_updates_with_vp_install() {
    let m = Machine::new();
    let vp_root = m.home.join(".local/share/vite-plus");
    let vp = vp_root.join("bin/vp");
    exe(
        &vp,
        &format!(
            "#!/bin/sh\necho \"vp $* PATH1=$(echo \"$PATH\" | cut -d: -f1)\" >> '{}'\n",
            m.log.display()
        ),
    );
    let entry = vp_root.join("js_runtime/node/26.14.0/lib/node_modules/@openai/codex/bin/codex.js");
    exe(&entry, &cli("vp-codex", "codex-cli 0.178.0", &m.log));
    std::fs::write(
        vp_root.join("js_runtime/node/26.14.0/lib/node_modules/@openai/codex/package.json"),
        r#"{"name":"@openai/codex","version":"0.178.0"}"#,
    )
    .unwrap();
    link(&entry, &vp_root.join("bin/codex"));
    m.record(&[&vp_root.join("bin")], &[]);
    let rows = installs(&m.probe());
    let codex = row(&rows, "codex");
    let update = update_command(codex, &m.login_path(), "0.179.0", None)
        .unwrap_or_else(|why| panic!("expected Vite+ update, got refusal: {why}"));
    assert!(
        update.label.contains("vp install -g @openai/codex@latest"),
        "{}",
        update.label
    );
    assert_eq!(m.run(&update.script).0, 0);
    assert!(
        m.log().starts_with("vp install -g @openai/codex@latest "),
        "{}",
        m.log()
    );
}

/// Gap 3 (macmini): Homebrew Caskroom (`grok-build`) runs `brew upgrade --cask grok-build` (never
/// the unrelated `grok` formula), and Cellar formulas run `brew upgrade <formula>`.
#[cfg(unix)]
#[test]
fn homebrew_formula_and_cask_update_with_brew_upgrade() {
    let m = Machine::new();
    let brew_root = m.root.join("opt/homebrew");
    let brew = brew_root.join("bin/brew");
    exe(
        &brew,
        &format!(
            "#!/bin/sh\necho \"brew $* AUTO=$HOMEBREW_NO_AUTO_UPDATE NI=$NONINTERACTIVE\" >> '{}'\n",
            m.log.display()
        ),
    );
    let grok_bin = brew_root.join("Caskroom/grok-build/2.0.21/grok");
    exe(&grok_bin, &cli("brew-grok", "grok 2.0.21", &m.log));
    link(&grok_bin, &brew_root.join("bin/grok"));

    let codex_bin =
        brew_root.join("Cellar/codex/0.178.0/libexec/lib/node_modules/@openai/codex/bin/codex.js");
    exe(&codex_bin, &cli("brew-codex", "codex-cli 0.178.0", &m.log));
    link(&codex_bin, &brew_root.join("bin/codex"));

    m.record(&[&brew_root.join("bin")], &[]);
    let rows = installs(&m.probe());

    let grok = row(&rows, "grok");
    let grok_upd = update_command(grok, &m.login_path(), "2.0.22", None)
        .unwrap_or_else(|why| panic!("expected Homebrew cask update, got refusal: {why}"));
    assert_eq!(grok_upd.label, "brew upgrade --cask grok-build");
    assert_eq!(m.run(&grok_upd.script).0, 0);

    let codex = row(&rows, "codex");
    let codex_upd = update_command(codex, &m.login_path(), "0.179.0", None)
        .unwrap_or_else(|why| panic!("expected Homebrew formula update, got refusal: {why}"));
    assert_eq!(codex_upd.label, "brew upgrade codex");
    assert_eq!(m.run(&codex_upd.script).0, 0);

    let log = m.log();
    assert!(
        log.contains("brew upgrade --cask grok-build AUTO=0 NI=1\n"),
        "{log}"
    );
    assert!(log.contains("brew upgrade codex AUTO=0 NI=1\n"), "{log}");
}

/// Gap 4 (macmini): Bun global installs work even when the provider recorded the resolved path or
/// when the binary lives in a nested platform sub-package under install/global/node_modules/<pkg>.
#[cfg(unix)]
#[test]
fn bun_global_resolved_real_path_and_nested_platform_package_update_with_bun_add() {
    let m = Machine::new();
    let bun_bin = m.home.join(".bun/bin");
    exe(
        &bun_bin.join("bun"),
        &format!(
            "#!/bin/sh\necho \"bun $* BUN_INSTALL=$BUN_INSTALL\" >> '{}'\n",
            m.log.display()
        ),
    );
    // Claude installed via Bun global, recorded by its resolved real path (Source::Provider).
    let claude_entry = m
        .home
        .join(".bun/install/global/node_modules/@anthropic-ai/claude-code/cli.js");
    exe(&claude_entry, &cli("bun-claude", "2.1.0", &m.log));
    std::fs::write(
        m.home
            .join(".bun/install/global/node_modules/@anthropic-ai/claude-code/package.json"),
        r#"{"name":"@anthropic-ai/claude-code","version":"2.1.0"}"#,
    )
    .unwrap();
    link(&claude_entry, &bun_bin.join("claude"));

    // OpenCode symlinked to a nested platform sub-package inside opencode-ai/node_modules/.
    let opencode_entry = m
        .home
        .join(".bun/install/global/node_modules/opencode-ai/node_modules/opencode-darwin-arm64/bin/opencode");
    exe(&opencode_entry, &cli("bun-opencode", "1.0.1", &m.log));
    std::fs::write(
        m.home
            .join(".bun/install/global/node_modules/opencode-ai/package.json"),
        r#"{"name":"opencode-ai","version":"1.0.1"}"#,
    )
    .unwrap();
    std::fs::write(
        m.home
            .join(".bun/install/global/node_modules/opencode-ai/node_modules/opencode-darwin-arm64/package.json"),
        r#"{"name":"opencode-darwin-arm64","version":"1.0.1"}"#,
    )
    .unwrap();
    link(&opencode_entry, &bun_bin.join("opencode"));

    m.record(&[&bun_bin], &[("claude", &claude_entry)]);
    let rows = installs(&m.probe());

    let claude = row(&rows, "claude");
    let claude_upd = update_command(claude, &m.login_path(), "2.2.0", None)
        .unwrap_or_else(|why| panic!("expected Bun update for claude: {why}"));
    assert_eq!(m.run(&claude_upd.script).0, 0);

    let opencode = row(&rows, "opencode");
    let opencode_upd = update_command(opencode, &m.login_path(), "1.0.2", None)
        .unwrap_or_else(|why| panic!("expected Bun update for nested opencode: {why}"));
    assert_eq!(m.run(&opencode_upd.script).0, 0);

    let log = m.log();
    assert!(
        log.contains("bun add -g @anthropic-ai/claude-code@latest "),
        "{log}"
    );
    assert!(log.contains("bun add -g opencode-ai@latest "), "{log}");
}

/// Gap 5 (workout-box): OpenCodex under a writable sibling Node prefix whose `npm prefix -g`
/// reports another prefix (`~/.local`) updates explicitly with `npm install -g --prefix <owning>`.
#[cfg(unix)]
#[test]
fn opencodex_npm_prefix_mismatch_updates_with_explicit_prefix() {
    let m = Machine::new();
    let elsewhere = m.home.join(".local");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let prefix = m.npm_prefix(
        "node-v24",
        OPENCODEX_PACKAGE,
        "ocx",
        "2.100.12",
        Some(&elsewhere),
    );
    m.record(&[&prefix.join("bin")], &[]);
    let rows = installs(&m.probe());
    let ocx = row(&rows, OPENCODEX);
    let update = update_command(ocx, &m.login_path(), "2.100.14", None)
        .unwrap_or_else(|why| panic!("expected explicit --prefix update for ocx: {why}"));
    assert_eq!(m.run(&update.script).0, 0);
    assert_eq!(
        m.log(),
        format!(
            "node-v24-npm install -g --prefix {p} --include=optional --allow-scripts={OPENCODEX_PACKAGE} {OPENCODEX_PACKAGE}@2.100.14 PATH1={p}/bin\n",
            p = prefix.display()
        )
    );
}

/// Gap 6: xAI-installed `grok` (`~/.grok/...`) and standalone `omo` (`~/.local/bin/omo`) use their
/// built-in self-update commands (`grok update`, `omo update`) rather than refusing or piping curl.
#[cfg(unix)]
#[test]
fn grok_and_omo_native_installs_self_update_safely() {
    let m = Machine::new();
    let grok = m.home.join(".grok/bin/grok");
    exe(&grok, &cli("native-grok", "grok 1.0.115", &m.log));
    let omo = m.home.join(".local/bin/omo");
    exe(&omo, &cli("native-omo", "omo 1.2.0", &m.log));
    m.record(&[grok.parent().unwrap(), omo.parent().unwrap()], &[]);
    let rows = installs(&m.probe());

    let grok_row = row(&rows, "grok");
    let grok_upd = update_command(grok_row, &m.login_path(), "1.0.116", None)
        .unwrap_or_else(|why| panic!("expected grok self-update: {why}"));
    assert_eq!(grok_upd.label, "grok update");
    assert_eq!(m.run(&grok_upd.script).0, 0);

    let omo_row = row(&rows, "omo");
    let omo_upd = update_command(omo_row, &m.login_path(), "1.2.1", None)
        .unwrap_or_else(|why| panic!("expected omo self-update: {why}"));
    assert_eq!(omo_upd.label, "omo update");
    assert_eq!(m.run(&omo_upd.script).0, 0);

    let log = m.log();
    assert!(log.contains("native-grok update "), "{log}");
    assert!(log.contains("native-omo update "), "{log}");
}

/// Gap 7A: When Grok's `agent` shadows `agent` on PATH, Cursor finds the real `cursor-agent` alias.
#[cfg(unix)]
#[test]
fn cursor_finds_real_cursor_agent_when_grok_owns_agent() {
    let m = Machine::new();
    let local_bin = m.home.join(".local/bin");
    let grok_host = m.home.join(".grok/downloads/agent-host-2.0.21");
    exe(
        &grok_host,
        &cli("grok-agent", "grok 2.0.21 [unified]", &m.log),
    );
    link(&grok_host, &local_bin.join("agent"));

    let real_cursor = m
        .home
        .join(".local/share/cursor-agent/versions/2026.12.04-3564be9/cursor-agent");
    exe(
        &real_cursor,
        &cli("real-cursor", "2026.12.04-3564be9", &m.log),
    );
    link(&real_cursor, &local_bin.join("cursor-agent"));

    m.record(&[&local_bin], &[]);
    let rows = installs(&m.probe());
    let cursor = row(&rows, "cursor");
    assert_eq!(
        cursor.command,
        local_bin.join("cursor-agent").display().to_string()
    );
    assert_eq!(cursor.version_text, "2026.12.04-3564be9");
    assert_eq!(cursor.refusal(), None);
}

/// Gap 3 security: Homebrew formula/cask name validation rejects flags and path traversal, and
/// OpenCodex under Homebrew remains refused (cannot pin exact Home-first version).
#[test]
fn homebrew_rejects_invalid_names_and_keeps_opencodex_refused() {
    assert!(is_valid_homebrew_name("grok-build"));
    assert!(is_valid_homebrew_name("node@22"));
    assert!(!is_valid_homebrew_name(""));
    assert!(!is_valid_homebrew_name("--cask"));
    assert!(!is_valid_homebrew_name("../evil"));
    assert!(!is_valid_homebrew_name("bad;name"));

    let mut ocx = Candidate {
        runtime: OPENCODEX.to_owned(),
        source: Source::Path,
        command: "/opt/homebrew/bin/ocx".to_owned(),
        real: "/opt/homebrew/Cellar/opencodex/2.100.12/bin/ocx".to_owned(),
        version_text: "2.100.12".to_owned(),
        npm: None,
        desktop_cli: None,
        bun: None,
        vite_plus: None,
        brew: Some("/opt/homebrew/bin/brew".to_owned()),
        empty_version_exit_zero: false,
        link_child: None,
        writable: None,
        windows: false,
    };
    refused_by(classify(OPENCODEX, &ocx), "Homebrew");

    ocx.runtime = "codex".to_owned();
    ocx.real = "/opt/homebrew/Cellar/--evil/1.0.0/bin/codex".to_owned();
    refused_by(classify("codex", &ocx), "Homebrew");
}

/// Gap 7B (macmini): when `opencode --version` exits 0 with empty stdout and stderr (e.g. a Node
/// wrapper swallowing SIGKILL of an unsigned binary), the probe records `empty_version_exit_zero`.
#[cfg(unix)]
#[test]
fn opencode_exit_zero_empty_stdout_is_flagged_by_probe() {
    let m = Machine::new();
    let local_bin = m.home.join(".local/bin");
    exe(&local_bin.join("opencode"), "#!/bin/sh\nexit 0\n");
    m.record(&[&local_bin], &[]);
    let rows = installs(&m.probe());
    let opencode = row(&rows, "opencode");
    assert_eq!(opencode.version_text, "");
    assert!(opencode.empty_version_exit_zero);
}

/// Anthropic's native macOS Claude Code installer unpacks releases into
/// `~/.local/share/claude/versions/bundles/<ver>@<hash>/claude.app/Contents/MacOS/claude`.
/// That bundle is owned by Claude Code's native updater, never a standalone GUI app bundle.
#[cfg(unix)]
#[test]
fn claude_native_macos_app_bundle_under_versions_updates_itself() {
    let m = Machine::new();
    let local_bin = m.home.join(".local/bin");
    let versions = m.home.join(".local/share/claude/versions");
    let bundled =
        versions.join("bundles/2.1.357@72a7498efce8.27d9ea44/claude.app/Contents/MacOS/claude");
    exe(
        &bundled,
        &cli("claude-native", "2.1.357 (Claude Code)", &m.log),
    );
    let version_link = versions.join("2.1.357");
    link(&bundled, &version_link);
    link(&version_link, &local_bin.join("claude"));

    // A shadowed Bun copy later on PATH must remain shadowed, never turning native Claude into a refusal.
    let bun_bin = m.home.join(".bun/bin");
    let bun_entry = m
        .home
        .join(".bun/install/global/node_modules/@anthropic-ai/claude-code/cli.js");
    exe(&bun_entry, &cli("claude-bun", "2.1.350", &m.log));
    link(&bun_entry, &bun_bin.join("claude"));

    m.record(&[&local_bin, &bun_bin], &[]);
    let rows = installs(&m.probe());
    let claude = row(&rows, "claude");
    assert_eq!(claude.kind, InstallKind::native(&["update"]), "{claude:?}");
    assert_eq!(claude.refusal(), None);
    assert_eq!(
        claude.shadowed,
        vec![bun_bin.join("claude").display().to_string()]
    );
    let update = update_command(claude, &m.login_path(), "2.1.360", None).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert!(m.log().starts_with("claude-native update "), "{}", m.log());

    // Custom XDG data home under /claude/versions/ also classifies as native.
    assert_eq!(
        posix(
            "claude",
            "/custom/xdg/claude/versions/bundles/2.1.357@abc/claude.app/Contents/MacOS/claude",
            None
        ),
        InstallKind::native(&["update"])
    );

    // Real GUI app bundles, nested app bundles, non-claude bundles, and Nix installs stay refused.
    for (runtime, real, word) in [
        (
            "claude",
            "/Applications/Claude.app/Contents/MacOS/claude",
            "Claude.app",
        ),
        (
            "claude",
            "/Users/u/Applications/Claude.app/Contents/MacOS/claude",
            "Claude.app",
        ),
        (
            "claude",
            "/Applications/Claude.app/Contents/Resources/claude/versions/2.1.0",
            "Claude.app",
        ),
        (
            "claude",
            "/Applications/Other.app/Contents/Resources/.local/share/claude/versions/bundles/2.1.357/claude.app/Contents/MacOS/claude",
            "Other.app",
        ),
        (
            "claude",
            "/u/.local/share/claude/versions/bundles/2.1.357/Other.app/Contents/MacOS/claude",
            "Other.app",
        ),
        (
            "codex",
            "/u/.local/share/claude/versions/bundles/2.1.357/claude.app/Contents/MacOS/codex",
            "claude.app",
        ),
        (
            "claude",
            "/nix/store/abc-claude/share/claude/versions/bundles/2.1.357/claude.app/Contents/MacOS/claude",
            "Nix",
        ),
    ] {
        refused_by(posix(runtime, real, None), word);
    }
}

/// When only Grok's unified `agent-host` owns `agent` and `cursor-agent` (no Cursor Agent installed),
/// Cursor is omitted as not installed instead of emitting a spurious warning row.
#[cfg(unix)]
#[test]
fn cursor_is_omitted_when_only_grok_owns_agent_and_cursor_agent() {
    let m = Machine::new();
    let local_bin = m.home.join(".local/bin");
    let grok_host = m.home.join(".grok/bin/agent-host");
    exe(
        &grok_host,
        &cli("grok-host", "grok 2.0.21 [unified]", &m.log),
    );
    link(&grok_host, &local_bin.join("agent"));
    link(&grok_host, &local_bin.join("cursor-agent"));

    m.record(&[&local_bin], &[]);
    let rows = installs(&m.probe());
    assert!(
        rows.iter().all(|r| r.row != "cursor"),
        "Grok-only machine must not emit a cursor row: {rows:#?}"
    );

    // Even if a stale provider record pointed cursor at Grok's agent, Cursor is still omitted.
    m.record(&[&local_bin], &[("cursor", &local_bin.join("agent"))]);
    let rows = installs(&m.probe());
    assert!(
        rows.iter().all(|r| r.row != "cursor"),
        "stale Grok provider record must not emit a cursor row: {rows:#?}"
    );
}

/// When Grok owns both `~/.local/bin/agent` and `~/.local/bin/cursor-agent`, a real Cursor Agent
/// later on PATH (under either `agent` or `cursor-agent`) is still discovered and updated normally.
#[cfg(unix)]
#[test]
fn cursor_skips_grok_agent_and_cursor_agent_to_find_real_cursor_later_on_path() {
    for alias in ["agent", "cursor-agent"] {
        let m = Machine::new();
        let local_bin = m.home.join(".local/bin");
        let later_bin = m.root.join("cursor-bin");
        let grok_host = m.home.join(".grok/bin/agent-host");
        exe(
            &grok_host,
            &cli("grok-host", "grok 2.0.21 [unified]", &m.log),
        );
        link(&grok_host, &local_bin.join("agent"));
        link(&grok_host, &local_bin.join("cursor-agent"));

        let real_cursor = m
            .home
            .join(".local/share/cursor-agent/versions/2026.12.04-3564be9/cursor-agent");
        exe(
            &real_cursor,
            &cli("real-cursor", "2026.12.04-3564be9", &m.log),
        );
        link(&real_cursor, &later_bin.join(alias));

        m.record(&[&local_bin, &later_bin], &[]);
        let rows = installs(&m.probe());
        let cursor = row(&rows, "cursor");
        assert_eq!(
            cursor.command,
            later_bin.join(alias).display().to_string(),
            "alias={alias}"
        );
        assert_eq!(cursor.version_text, "2026.12.04-3564be9");
        assert_eq!(cursor.kind, InstallKind::native(&["update"]));
        assert_eq!(cursor.refusal(), None);
        assert!(
            cursor.shadowed.is_empty(),
            "Grok's binaries must not appear as shadowed Cursor copies: {:?}",
            cursor.shadowed
        );
    }
}

/// Standalone OpenCodex binaries at `~/.local/bin/ocx` or `/usr/local/bin/ocx` classify cleanly as
/// native OpenCodex installs when writable, and give an accurate ownership/permission refusal when
/// not writable (instead of "cannot tell how OpenCodex was installed").
#[cfg(unix)]
#[test]
fn standalone_opencodex_classifies_writable_and_refuses_unwritable_honestly() {
    use std::os::unix::fs::PermissionsExt;

    // 1. Writable ~/.local/bin/ocx updates through ocx's pinned orchestrated update.
    let m = Machine::new();
    let local_bin = m.home.join(".local/bin");
    exe(
        &local_bin.join("ocx"),
        &cli("local-ocx", "opencodex 2.100.27", &m.log),
    );
    m.record(&[&local_bin], &[]);
    let rows = installs(&m.probe());
    let ocx = row(&rows, OPENCODEX);
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexPackage {
            installer: "native",
            npm_prefix: None,
        }
    );
    let update = update_command(ocx, &m.login_path(), "2.100.35", Some(TOKEN)).unwrap();
    assert_eq!(m.run(&update.script).0, 0);
    assert!(
        m.log().starts_with(
            "local-ocx update --yes --json --version 2.100.35 --expect-plan tok_0123456789abcdef "
        ),
        "{}",
        m.log()
    );

    // 2. Writable /usr/local/bin/ocx (simulated under fixture root) classifies as native.
    let m2 = Machine::new();
    let sys_bin = m2.root.join("usr/local/bin");
    let sys_ocx = sys_bin.join("ocx");
    exe(&sys_ocx, &cli("sys-ocx", "opencodex 2.100.27", &m2.log));
    m2.record(&[&sys_bin], &[]);
    let rows = installs(&m2.probe());
    assert_eq!(
        row(&rows, OPENCODEX).kind,
        InstallKind::OpenCodexPackage {
            installer: "native",
            npm_prefix: None,
        }
    );

    // 3. Unwritable /usr/local/bin/ocx (read-only dir/file) is refused naming permissions, not "cannot tell".
    std::fs::set_permissions(&sys_ocx, std::fs::Permissions::from_mode(0o555)).unwrap();
    std::fs::set_permissions(&sys_bin, std::fs::Permissions::from_mode(0o555)).unwrap();
    let ro_rows = installs(&m2.probe());
    std::fs::set_permissions(&sys_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&sys_ocx, std::fs::Permissions::from_mode(0o755)).unwrap();
    let why = row(&ro_rows, OPENCODEX)
        .refusal()
        .expect("unwritable /usr/local/bin/ocx must be refused");
    assert!(
        why.contains("cannot write") && why.contains("sudo"),
        "{why}"
    );
    assert!(
        !why.contains("cannot tell how OpenCodex"),
        "must not fall through to unknown install reason: {why}"
    );

    // 4. Symlink inside an unwritable /usr/local/bin pointing to a writable user binary is also refused.
    let m3 = Machine::new();
    let ro_sys_bin = m3.root.join("usr/local/bin");
    let user_ocx = m3.home.join(".local/share/opencodex/bin/ocx");
    exe(&user_ocx, &cli("user-ocx", "opencodex 2.100.27", &m3.log));
    link(&user_ocx, &ro_sys_bin.join("ocx"));
    std::fs::set_permissions(&ro_sys_bin, std::fs::Permissions::from_mode(0o555)).unwrap();
    m3.record(&[&ro_sys_bin], &[]);
    let ro_link_rows = installs(&m3.probe());
    std::fs::set_permissions(&ro_sys_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let why = row(&ro_link_rows, OPENCODEX)
        .refusal()
        .expect("symlink in unwritable dir must be refused");
    assert!(why.contains("cannot write"), "{why}");

    // 5. System path without WRITABLE fact (e.g. older probe) is refused honestly, and unknown/source paths stay refused.
    let parsed_unverified = parse_probe(
        "CAND\topencodex\tpath\t/usr/local/bin/ocx\t/usr/local/bin/ocx\topencodex 2.100.27\n",
    );
    let why = row(&installs(&parsed_unverified), OPENCODEX)
        .refusal()
        .expect("unverified system /usr/local/bin/ocx must be refused");
    assert!(why.contains("write") && why.contains("sudo"), "{why}");

    refused_by(
        posix(OPENCODEX, "/srv/custom/ocx", None),
        "cannot tell how OpenCodex",
    );
    refused_by(
        posix(OPENCODEX, "/home/u/src/opencodex/bin/ocx", None),
        "cannot tell how OpenCodex",
    );
    refused_by(
        posix(OPENCODEX, "/home/u/src/opencodex/bin/ocx.mjs", None),
        "source checkout",
    );
}
