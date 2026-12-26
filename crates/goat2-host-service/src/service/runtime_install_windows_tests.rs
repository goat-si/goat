//! The Windows install kinds (pure) and the probe's path rules.

use super::*;
use crate::service::runtime_install::{Candidate, InstallKind, LinkChildStatus, NpmFacts, Source};

fn cand(runtime: &str, command: &str, real: &str, npm: Option<NpmFacts>) -> Candidate {
    Candidate {
        runtime: runtime.to_owned(),
        source: Source::Path,
        command: command.to_owned(),
        real: real.to_owned(),
        version_text: "0.170.0".to_owned(),
        npm,
        desktop_cli: None,
        link_child: None,
        bun: None,
        vite_plus: None,
        brew: None,
        empty_version_exit_zero: false,
        writable: None,
        windows: true,
    }
}

const PREFIX: &str = r"C:\Users\super\AppData\Roaming\npm";

fn npm(reported: &str, found: bool) -> NpmFacts {
    NpmFacts {
        prefix: PREFIX.to_owned(),
        npm_present: found,
        reported_prefix: reported.to_owned(),
        node: found.then(|| r"C:\Program Files\nodejs\node.exe".to_owned()),
        npm_cli: found
            .then(|| r"C:\Program Files\nodejs\node_modules\npm\bin\npm-cli.js".to_owned()),
        path_npm: None,
        writable: true,
    }
}

/// Stopping a probe ends what the program it started has started.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_probe_leaves_nothing_running() {
    let held = std::sync::Arc::new(goat2_host_testkit::held_git::HeldGit::waiting());
    let path = std::env::var_os("PATH").unwrap();
    let probe = tokio::spawn({
        let held = std::sync::Arc::clone(&held);
        async move {
            let mut args = vec![OsStr::new("-C"), held.dir().as_os_str()];
            args.extend(held.args().map(OsStr::new));
            read_output(Path::new("git"), &args, &path).await
        }
    });
    let pid = held.started();
    probe.abort();
    let _ = probe.await;
    assert!(held.ends(pid), "a process outlived the stopped probe");
}

#[test]
fn windows_paths_are_recognized_and_compared_as_windows_does() {
    assert!(is_windows_absolute(r"C:\Users\x"));
    assert!(is_windows_absolute("c:/Users/x"));
    assert!(is_windows_absolute(r"\\server\share\x"));
    assert!(!is_windows_absolute("C:codex"));
    assert!(!is_windows_absolute(r"bin\codex.exe"));
    assert!(!is_windows_absolute("/usr/bin/codex"));
    assert_eq!(
        normalized(r"C:\Users\Super\AppData\Roaming\npm\"),
        "c:/users/super/appdata/roaming/npm"
    );
    assert_eq!(
        path_extensions(Some(OsStr::new(".COM;.EXE;.BAT;.CMD;.PY;bad;.toolongext"))),
        ["com", "exe", "bat", "cmd", "py"]
    );
    assert_eq!(path_extensions(None), ["com", "exe", "bat", "cmd"]);
}

/// PC1's Codex: npm's shim in %APPDATA%\npm, updated by the npm that owns that prefix.
#[test]
fn an_npm_shim_with_its_own_npm_is_an_npm_install() {
    let shim = format!(r"{PREFIX}\codex.cmd");
    // npm prints the prefix in its own spelling; Windows compares paths without case.
    let c = cand(
        "codex",
        &shim,
        &shim,
        Some(npm(&PREFIX.to_uppercase(), true)),
    );
    assert_eq!(
        classify("codex", &c),
        InstallKind::WindowsNpm {
            prefix: PREFIX.to_owned(),
            package: "@openai/codex",
            node: r"C:\Program Files\nodejs\node.exe".to_owned(),
            npm_cli: r"C:\Program Files\nodejs\node_modules\npm\bin\npm-cli.js".to_owned(),
        }
    );
}

/// #4746: an npm whose own global prefix is elsewhere (a user .npmrc prefix=) still updates this
/// prefix, because the update names it with --prefix; only no npm at all is refused.
#[test]
fn an_npm_reporting_another_prefix_updates_this_one_and_no_npm_is_refused() {
    let shim = format!(r"{PREFIX}\codex.cmd");
    let other = cand("codex", &shim, &shim, Some(npm(r"C:\nvm\v22", true)));
    let kind = classify("codex", &other);
    assert!(
        matches!(&kind, InstallKind::WindowsNpm { prefix, .. } if prefix == PREFIX),
        "{kind:?}"
    );
    let install = RuntimeInstall {
        row: "codex".into(),
        runtime: "codex".into(),
        command: shim.clone(),
        real: shim.clone(),
        version_text: "0.170.0".into(),
        empty_version_exit_zero: false,
        kind,
        shadowed: Vec::new(),
        first_on_path: true,
    };
    let update = update_command(&install, r"C:\Windows", "0.171.0").unwrap();
    let args: Vec<String> = update
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let at = args.iter().position(|a| a == "--prefix").expect("--prefix");
    assert_eq!(args[at + 1], PREFIX);
    let none = cand("codex", &shim, &shim, Some(npm("", false)));
    let InstallKind::Refused(why) = classify("codex", &none) else {
        panic!("refused")
    };
    assert!(why.contains("found no npm"), "{why}");
}

#[test]
fn installs_other_managers_own_are_refused_naming_that_manager() {
    let cases = [
        (
            r"C:\Users\x\AppData\Local\Microsoft\WinGet\Links\codex.exe",
            "winget upgrade",
        ),
        (r"C:\Users\x\scoop\shims\codex.exe", "scoop update"),
        (r"C:\ProgramData\chocolatey\bin\codex.exe", "choco upgrade"),
        (
            r"C:\Users\x\AppData\Local\Volta\bin\codex.exe",
            "volta install",
        ),
        (r"C:\Users\x\AppData\Local\pnpm\codex.exe", "pnpm"),
        (r"C:\Users\x\.bun\bin\codex.exe", "bun"),
    ];
    for (path, says) in cases {
        let InstallKind::Refused(why) = classify("codex", &cand("codex", path, path, None)) else {
            panic!("{path} refused")
        };
        assert!(why.contains(says), "{path}: {why}");
    }
}

/// PC1's Claude Code: the native Windows installer's claude.exe updates itself.
#[test]
fn claude_codes_native_windows_install_updates_itself() {
    let exe = r"C:\Users\super\.local\bin\claude.exe";
    assert_eq!(
        classify("claude", &cand("claude", exe, exe, None)),
        InstallKind::native(&["update"])
    );
}

#[test]
fn opencodex_and_unknown_installs_are_refused_honestly() {
    let ocx = r"C:\Tools\custom\ocx.exe";
    assert_eq!(
        classify(OPENCODEX, &cand(OPENCODEX, ocx, ocx, None)),
        InstallKind::Refused(OPENCODEX_WINDOWS.into())
    );
    let grok = r"C:\Users\super\.grok\bin\agy.exe";
    let InstallKind::Refused(why) = classify("agy", &cand("agy", grok, grok, None)) else {
        panic!("refused")
    };
    assert!(why.starts_with("GOAT cannot tell how agy"), "{why}");
    let InstallKind::Refused(why) = classify("codex", &cand("codex", "codex.cmd", "", None)) else {
        panic!("refused")
    };
    assert!(why.contains("could not resolve"), "{why}");
}

#[test]
fn the_npm_prefix_comes_from_the_package_layout() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    let pkg = prefix.join("node_modules").join("@openai").join("codex");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"@openai/codex","version":"0.174.0"}"#,
    )
    .unwrap();
    let shim = prefix.join("codex.cmd");
    // Another program named codex.cmd beside the npm folder is not npm's shim.
    std::fs::write(&shim, "@echo off\r\nC:\\tools\\codex.exe %*\r\n").unwrap();
    let real = shim.to_string_lossy().into_owned();
    assert_eq!(npm_prefix_of(&shim, &real, "@openai/codex"), None);
    // npm's cmd-shim names the package it starts.
    std::fs::write(
        &shim,
        "@ECHO off\r\n\"%_prog%\" \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n",
    )
    .unwrap();
    assert_eq!(
        npm_prefix_of(&shim, &real, "@openai/codex").as_deref(),
        Some(prefix)
    );
    assert_eq!(
        package_version(prefix, "@openai/codex").as_deref(),
        Some("0.174.0")
    );
    // The native binary inside the package (what PC1's provider runs) names the same prefix.
    let exe = pkg.join("vendor").join("codex.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    assert_eq!(
        npm_prefix_of(&exe, &exe.to_string_lossy(), "@openai/codex").as_deref(),
        Some(prefix)
    );
    // A shim beside another package's folder is not this package's install.
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"not-codex","version":"1.0.0"}"#,
    )
    .unwrap();
    assert_eq!(npm_prefix_of(&shim, &real, "@openai/codex"), None);
    // An exe outside any package, with no package beside it, is no npm install.
    let lone = prefix.join("tools").join("codex.exe");
    std::fs::create_dir_all(lone.parent().unwrap()).unwrap();
    std::fs::write(&lone, "").unwrap();
    assert_eq!(
        npm_prefix_of(&lone, &lone.to_string_lossy(), "@openai/codex"),
        None
    );
}

#[test]
fn path_hits_follow_path_order_and_pathext() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("codex"), "").unwrap(); // extensionless: Windows never starts it
    std::fs::write(a.join("codex.cmd"), "").unwrap();
    std::fs::write(b.join("codex.exe"), "").unwrap();
    let path = std::env::join_paths([&a, &b]).unwrap();
    let exts = path_extensions(Some(OsStr::new(".EXE;.CMD")));
    assert_eq!(
        path_hits("codex", &path, &exts),
        [a.join("codex.cmd"), b.join("codex.exe")]
    );
}

/// npm's cmd-shim, as a clean Windows machine wrote it (npm 11, 2026-12-07), names its target on
/// its last line; a script that only mentions the package does not count.
#[test]
fn only_npms_cmd_shim_line_names_the_package_it_starts() {
    let codex = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";
    assert_eq!(
        npm_cmd_shim_target(codex).as_deref(),
        Some("node_modules/@openai/codex/bin/codex.js")
    );
    let older = "@\"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\"   %*";
    assert_eq!(
        npm_cmd_shim_target(older).as_deref(),
        Some("node_modules/@openai/codex/bin/codex.js")
    );
    for foreign in [
        "@echo off\r\nREM node_modules\\@openai\\codex\\x\r\nC:\\tools\\codex.exe %*",
        "@echo off\r\nREM \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*",
        "\"%dp0%\\..\\node_modules\\@openai\\codex\\bin\\codex.js\" %*",
        "\"C:\\x\\node_modules\\@openai\\codex\\bin\\codex.js\" %*",
        "\"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\"",
    ] {
        assert_eq!(npm_cmd_shim_target(foreign), None, "{foreign}");
    }
}

/// A hand-edited PATH with an unmatched quote hides nothing after it: Windows' own process search
/// does not read quotes, but std's split_paths took the rest of PATH as one quoted entry
/// (fuck-powershell path-unmatched-quote-swallows, docs/design/windows-landmine-audit.md WA-7).
#[cfg(windows)]
#[test]
fn path_hits_survive_an_unmatched_quote() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(b.join("codex.exe"), "").unwrap();
    let path = format!(
        "{};\"{};{}",
        a.display(),
        dir.path().join("broken").display(),
        b.display()
    );
    let exts = path_extensions(Some(OsStr::new(".EXE;.CMD")));
    assert_eq!(
        path_hits("codex", OsStr::new(&path), &exts),
        [b.join("codex.exe")]
    );
}

// ---------------------------------------------------------------------------------------------
// #4770: native installs, managers, PATH rules, npm through shims
// ---------------------------------------------------------------------------------------------

#[track_caller]
fn refused_by(kind: InstallKind, word: &str) {
    match kind {
        InstallKind::Refused(why) | InstallKind::OtherProgram(why) => {
            assert!(why.contains(word), "{why}")
        }
        other => panic!("refused naming {word}: {other:?}"),
    }
}

fn install_of(runtime: &str, command: &str, kind: InstallKind) -> RuntimeInstall {
    RuntimeInstall {
        row: runtime.into(),
        runtime: runtime.into(),
        command: command.into(),
        real: command.into(),
        version_text: String::new(),
        empty_version_exit_zero: false,
        kind,
        shadowed: Vec::new(),
        first_on_path: true,
    }
}

/// The vendors' own Windows installers (install.ps1 of Google, OpenAI, OpenCode, Anthropic) keep a
/// native .exe GOAT starts directly; a script launcher in front of one is not started.
#[test]
fn native_windows_installs_update_through_their_own_exe() {
    let local = r"C:\Users\a\AppData\Local";
    let agy = format!(r"{local}\agy\bin\agy.exe");
    assert_eq!(
        classify("agy", &cand("agy", &agy, &agy, None)),
        InstallKind::native(&["update"])
    );
    let codex = format!(r"{local}\Programs\OpenAI\Codex\bin\codex.exe");
    let release = r"C:\Users\a\.codex\packages\standalone\releases\0.170.0-x86_64-pc-windows-msvc\bin\codex.exe";
    let kind = classify("codex", &cand("codex", &codex, release, None));
    assert_eq!(
        kind,
        InstallKind::SelfUpdating {
            args: &["update"],
            codex_home: Some(r"C:\Users\a\.codex".to_owned())
        }
    );
    let update = update_command(&install_of("codex", &codex, kind), "PATH", "0.171.0").unwrap();
    assert_eq!(
        update.env,
        [(
            OsString::from("CODEX_HOME"),
            OsString::from(r"C:\Users\a\.codex")
        )]
    );
    let opencode = r"C:\Users\a\.opencode\bin\opencode.exe";
    assert_eq!(
        classify("opencode", &cand("opencode", opencode, opencode, None)),
        InstallKind::native(&["upgrade", "--method", "curl"])
    );
    // Claude Code's launcher linked into its versions folder.
    let claude = r"C:\Users\a\.local\bin\claude.exe";
    let version = r"C:\Users\a\.local\share\claude\versions\2.1.0";
    assert_eq!(
        classify("claude", &cand("claude", claude, version, None)),
        InstallKind::native(&["update"])
    );
    refused_by(
        classify(
            "claude",
            &cand("claude", r"C:\Users\a\.local\bin\claude.cmd", version, None),
        ),
        "never a script launcher",
    );
    let grok = r"C:\Users\a\.grok\bin\grok.exe";
    assert_eq!(
        classify("grok", &cand("grok", grok, grok, None)),
        InstallKind::native(&["update"])
    );
    let agent = r"C:\Users\a\.grok\bin\agent.exe";
    refused_by(
        classify("cursor", &cand("cursor", agent, agent, None)),
        "Grok's CLI",
    );
    let omo = r"C:\Users\a\.local\bin\omo.exe";
    assert_eq!(
        classify("omo", &cand("omo", omo, omo, None)),
        InstallKind::native(&["update"])
    );
}

#[test]
fn mise_nodes_npm_globals_are_npm_and_other_managers_are_named() {
    let shim = r"C:\Users\a\AppData\Local\mise\installs\node\22.1.0\codex.cmd";
    assert!(matches!(
        classify("codex", &cand("codex", shim, shim, Some(npm(PREFIX, true)))),
        InstallKind::WindowsNpm { .. }
    ));
    let tool = r"C:\Users\a\AppData\Local\mise\installs\npm-openai-codex\1\codex.cmd";
    refused_by(
        classify("codex", &cand("codex", tool, tool, Some(npm(PREFIX, true)))),
        "mise",
    );
    for (real, word) in [
        (r"C:\Users\a\.cargo\bin\codex.exe", "cargo"),
        (
            r"C:\Users\a\AppData\Roaming\uv\tools\codex\Scripts\codex.exe",
            "uv tool",
        ),
        (r"C:\Users\a\pipx\venvs\codex\Scripts\codex.exe", "pipx"),
        (
            r"C:\Users\a\AppData\Local\Yarn\Data\global\node_modules\.bin\codex.cmd",
            "yarn global",
        ),
    ] {
        refused_by(classify("codex", &cand("codex", real, real, None)), word);
    }
}

/// npm's cmd-shim puts a script's shebang flags between `"%_prog%"` and the target.
#[test]
fn a_cmd_shim_with_node_flags_still_names_its_target() {
    let shim = "endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\" --no-warnings --enable-source-maps \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";
    assert_eq!(
        npm_cmd_shim_target(shim).as_deref(),
        Some("node_modules/@openai/codex/bin/codex.js")
    );
}

/// PATHEXT listing .PS1 before .CMD makes PATH find npm's .ps1; the npm cmd-shim .cmd beside it is
/// what GOAT's launcher starts (windows_shim::resolve), so that is the hit. A .ps1 alone, or beside
/// a .cmd that is not npm's or whose target is missing, is refused naming PATHEXT. A PATH entry with
/// spaces around it is still that folder.
#[test]
fn powershell_first_pathext_is_refused_and_padded_path_entries_are_folders() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("codex.ps1"), "").unwrap();
    let shim = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.exe\"   %*\r\n";
    std::fs::write(a.join("codex.cmd"), shim).unwrap();
    let ps1_first = path_extensions(Some(OsStr::new(".PS1;.CMD")));
    let path = std::env::join_paths([&a]).unwrap();
    // The shim's target is missing: not what the launcher starts.
    assert_eq!(path_hits("codex", &path, &ps1_first), [a.join("codex.ps1")]);
    // One component per join: a backslash is an ordinary file name character on Linux and macOS.
    let target = ["node_modules", "@openai", "codex", "bin"]
        .iter()
        .fold(a.clone(), |dir, part| dir.join(part));
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("codex.exe"), "").unwrap();
    assert_eq!(path_hits("codex", &path, &ps1_first), [a.join("codex.cmd")]);
    // A .cmd that is not npm's cmd-shim is not taken either.
    std::fs::write(a.join("codex.cmd"), "@echo off\r\nnode %~dp0\\x.js %*\r\n").unwrap();
    assert_eq!(path_hits("codex", &path, &ps1_first), [a.join("codex.ps1")]);
    std::fs::remove_file(a.join("codex.cmd")).unwrap();
    let hits = path_hits("codex", &path, &ps1_first);
    assert_eq!(hits, [a.join("codex.ps1")]);
    let ps1 = hits[0].to_string_lossy().into_owned();
    refused_by(
        classify("codex", &cand("codex", &ps1, &ps1, None)),
        "PATHEXT lists .PS1 before .CMD",
    );
    std::fs::write(a.join("codex.cmd"), "").unwrap();
    let exts = path_extensions(None);
    let padded = format!("  {}  ", a.display());
    assert_eq!(
        path_hits("codex", OsStr::new(&padded), &exts),
        [a.join("codex.cmd")]
    );
}

/// std starts the first `<name>.exe` on PATH (then in its own folders) before any earlier .cmd.
#[test]
fn the_exe_std_starts_comes_before_earlier_cmd_shims() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    let system = dir.path().join("system");
    for d in [&a, &b, &system] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(a.join("codex.cmd"), "").unwrap();
    let exts = path_extensions(None);
    let only_a = std::env::join_paths([&a]).unwrap();
    assert_eq!(
        launch_order("codex", &only_a, &exts, &[]),
        [a.join("codex.cmd")]
    );
    std::fs::write(b.join("codex.exe"), "").unwrap();
    let both = std::env::join_paths([&a, &b]).unwrap();
    assert_eq!(
        launch_order("codex", &both, &exts, &[]),
        [b.join("codex.exe"), a.join("codex.cmd")]
    );
    std::fs::write(system.join("codex.exe"), "").unwrap();
    let folders = [system.display().to_string()];
    assert_eq!(
        launch_order("codex", &only_a, &exts, &folders),
        [system.join("codex.exe"), a.join("codex.cmd")]
    );
}

#[cfg(unix)]
fn npm_beside(dir: &Path) -> PathBuf {
    let cli = dir.join("node_modules/npm/bin/npm-cli.js");
    std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
    std::fs::write(&cli, "").unwrap();
    cli
}

/// WinGet Links (a link to node.exe) and Scoop (`node.exe` + `node.shim`) put no npm beside the
/// node.exe on PATH; the npm beside the real node is the one.
#[cfg(unix)]
#[test]
fn a_linked_or_scoop_shimmed_node_finds_the_npm_beside_the_real_node() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let exts = path_extensions(None);
    let nodejs = root.join("nodejs");
    std::fs::create_dir_all(&nodejs).unwrap();
    std::fs::write(nodejs.join("node.exe"), "").unwrap();
    let cli = npm_beside(&nodejs);
    let links = root.join("WinGet/Links");
    std::fs::create_dir_all(&links).unwrap();
    std::os::unix::fs::symlink(nodejs.join("node.exe"), links.join("node.exe")).unwrap();
    let path = std::env::join_paths([&links]).unwrap();
    assert_eq!(
        npm_candidates(&root.join("prefix"), &path, &exts),
        [(nodejs.join("node.exe"), cli)]
    );
    let current = root.join("scoop/apps/nodejs/current");
    std::fs::create_dir_all(&current).unwrap();
    std::fs::write(current.join("node.exe"), "").unwrap();
    let scoop_cli = npm_beside(&current);
    let shims = root.join("scoop/shims");
    std::fs::create_dir_all(&shims).unwrap();
    std::fs::write(shims.join("node.exe"), "").unwrap();
    std::fs::write(
        shims.join("node.shim"),
        format!("path = \"{}\"\r\n", current.join("node.exe").display()),
    )
    .unwrap();
    let path = std::env::join_paths([&shims]).unwrap();
    assert_eq!(
        npm_candidates(&root.join("prefix"), &path, &exts),
        [(current.join("node.exe"), scoop_cli)]
    );
}

/// nvm-windows' `C:\nvm4w\nodejs` is a junction: npm reports the prefix through it. And a node.exe
/// shim GOAT cannot read (Volta, Chocolatey, mise) says where its node really is.
#[cfg(unix)]
#[tokio::test]
async fn npm_prefixes_compare_as_real_paths_and_shims_report_their_node() {
    use crate::service::runtime_install::tests::exe;
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let exts = path_extensions(None);
    let prefix = root.join("real/npm");
    std::fs::create_dir_all(&prefix).unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("nvm4w")).unwrap();
    let node = |name: &str, answer: &str| {
        let d = root.join(name);
        exe(
            &d.join("node.exe"),
            &format!(
                "#!/bin/sh\nif [ \"$2 $3\" = \"prefix -g\" ]; then echo '{answer}'; exit 0; fi\nexit 1\n"
            ),
        );
        npm_beside(&d);
        d
    };
    let a = node("a", &root.join("nvm4w/npm").display().to_string());
    let b = node("b", "/elsewhere");
    let path = std::env::join_paths([&a, &b]).unwrap();
    let facts = npm_facts(&prefix, &path, &exts).await;
    assert_eq!(
        facts.node.as_deref(),
        Some(a.join("node.exe").to_string_lossy().as_ref())
    );
    // A shim with no npm beside it answers process.execPath.
    let image = node("image", &prefix.display().to_string());
    let volta = root.join("Volta");
    exe(
        &volta.join("node.exe"),
        &format!(
            "#!/bin/sh\nif [ \"$1 $2\" = \"-p process.execPath\" ]; then echo '{}'; exit 0; fi\nexit 1\n",
            image.join("node.exe").display()
        ),
    );
    let path = std::env::join_paths([&volta]).unwrap();
    let facts = npm_facts(&prefix, &path, &exts).await;
    assert!(facts.npm_present);
    assert_eq!(
        facts.node.as_deref(),
        Some(image.join("node.exe").to_string_lossy().as_ref())
    );
    assert_eq!(facts.reported_prefix, prefix.display().to_string());
    // A regular node with its own npm later on PATH does not hide the shim's.
    let path = std::env::join_paths([&volta, &b]).unwrap();
    let facts = npm_facts(&prefix, &path, &exts).await;
    assert_eq!(
        facts.node.as_deref(),
        Some(image.join("node.exe").to_string_lossy().as_ref())
    );
}

/// After an update, an npm install whose .cmd shim is gone does not count as updated.
#[tokio::test]
async fn an_npm_install_whose_shim_is_gone_has_no_version() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    let pkg = prefix.join("node_modules/@openai/codex");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"@openai/codex","version":"0.175.0"}"#,
    )
    .unwrap();
    let shim = prefix.join("codex.cmd");
    std::fs::write(&shim, "").unwrap();
    let install = install_of(
        "codex",
        &shim.to_string_lossy(),
        InstallKind::WindowsNpm {
            prefix: prefix.to_string_lossy().into_owned(),
            package: "@openai/codex",
            node: "node.exe".into(),
            npm_cli: "npm-cli.js".into(),
        },
    );
    assert_eq!(
        current_version(&install, "").await.as_deref(),
        Ok("0.175.0")
    );
    std::fs::remove_file(&shim).unwrap();
    let err = current_version(&install, "").await.unwrap_err();
    assert!(err.contains("is gone"), "{err}");
}

/// A native `--version` that prints its version under a banner line still has a version: the first
/// 5 stdout lines, blank ones counted, are kept on one line, as the POSIX probe keeps them (#4796).
#[test]
fn a_version_under_a_banner_line_is_kept() {
    // As the POSIX probe: `head -n 5 | tr '\t\r\n' '   '`, then trimmed.
    assert_eq!(
        version_lines("Tool CLI\r\n\r\n\tv1.2.3\r\n"),
        "Tool CLI     v1.2.3"
    );
    assert_eq!(version_lines("0.170.0\r\n"), "0.170.0");
    assert_eq!(version_lines("1\n2\n3\n4\n5\n6.0.0\n"), "1 2 3 4 5");
    assert_eq!(version_lines("codex\t0.170.0\n"), "codex 0.170.0");
    assert_eq!(version_lines("\n \r\n"), "");
    // Blank lines count toward the five, as `head -n 5` counts them.
    assert_eq!(version_lines("\n\n\n\nTool\n1.2.3\n"), "Tool");
}

/// cc-01/03/04/05 on Windows: the `ocx-child.exe` OpenCodex Remote Link plants is the linking
/// Home's agent wherever it sits, and the probe looks where OpenCodex puts it (src/link/
/// remote-windows.ts: the hand-placed copy, then the planted one under %USERPROFILE%\.cache or
/// %LOCALAPPDATA%).
#[test]
fn a_planted_ocx_child_exe_is_the_link_homes_agent() {
    let planted = r"C:\Users\super\AppData\Local\opencodex\bin\ocx-child.exe";
    let c = cand(OPENCODEX, planted, planted, None);
    assert_eq!(
        classify(OPENCODEX, &c),
        InstallKind::OpenCodexLinkChild(LinkChildStatus::default())
    );
    let profile = Path::new(r"C:\Users\super");
    let local = Path::new(r"C:\Users\super\AppData\Local");
    let in_profile = [
        profile.join(".local").join("bin").join("ocx-child.exe"),
        profile
            .join(".cache")
            .join("opencodex")
            .join("bin")
            .join("ocx-child.exe"),
    ];
    let mut all = in_profile.to_vec();
    all.push(local.join("opencodex").join("bin").join("ocx-child.exe"));
    assert_eq!(
        link_child_files(Some(local.as_os_str()), Some(profile.as_os_str())),
        all
    );
    assert_eq!(
        link_child_files(None, Some(profile.as_os_str())),
        in_profile
    );
    assert!(link_child_files(None, None).is_empty());
}

/// The Windows probe reads a planted `ocx-child.exe` natively: its version and `status --json`.
#[cfg(unix)]
#[tokio::test]
async fn the_windows_probe_reads_a_planted_ocx_child() {
    use crate::service::runtime_install::tests::{exe, fixture_tools, link_child_cli};
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let log = root.join("log");
    std::fs::write(&log, "").unwrap();
    let child = root.join("Local/opencodex/bin/ocx-child.exe");
    exe(&child, &link_child_cli(&log, "client", false));
    // The fake agent is a shell script: its PATH holds the tools it runs.
    let tools = fixture_tools(&root);
    let facts = probe_in(
        tools.as_os_str(),
        None,
        None,
        &[],
        std::slice::from_ref(&child),
    )
    .await;
    let rows = crate::service::runtime_install::installs(&facts);
    let ocx = rows
        .iter()
        .find(|r| r.row == OPENCODEX)
        .expect("an OpenCodex row");
    assert_eq!(ocx.command, child.display().to_string());
    assert_eq!(ocx.version_text, "opencodex 2.98.0");
    assert_eq!(
        ocx.kind,
        InstallKind::OpenCodexLinkChild(LinkChildStatus {
            attached: Some(true),
            running: Some(false),
            port: Some(10100),
        })
    );
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "");
}

/// Gap 1 + desktop-7ita50e: Windows OpenCodex npm installs (`AppData\Roaming\npm\ocx.cmd` and
/// sibling extensionless `ocx`) update via WindowsNpm without false shadowing, and native `ocx.exe`
/// classifies as an updatable OpenCodex package.
#[test]
fn windows_opencodex_npm_and_native_and_sibling_shim_pair() {
    let mut writable_npm = npm(PREFIX, true);
    writable_npm.writable = true;
    let ocx_cmd = format!(r"{PREFIX}\ocx.cmd");
    let kind = classify(
        OPENCODEX,
        &cand(OPENCODEX, &ocx_cmd, &ocx_cmd, Some(writable_npm.clone())),
    );
    assert_eq!(
        kind,
        InstallKind::WindowsNpm {
            prefix: PREFIX.to_owned(),
            package: "@bitkyc08/opencodex",
            node: r"C:\Program Files\nodejs\node.exe".to_owned(),
            npm_cli: r"C:\Program Files\nodejs\node_modules\npm\bin\npm-cli.js".to_owned(),
        }
    );
    let install = install_of(OPENCODEX, &ocx_cmd, kind);
    let update = update_command(&install, r"C:\Windows", "2.100.14").unwrap();
    let args: Vec<String> = update
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.iter().any(|a| a == "--include=optional"), "{args:?}");
    assert!(
        args.iter().any(|a| a == "@bitkyc08/opencodex@2.100.14"),
        "{args:?}"
    );

    // Sibling extensionless `ocx` and `ocx.cmd` in the same npm folder must NOT shadow each other.
    let ocx_bare = format!(r"{PREFIX}\ocx");
    let facts = ProbeFacts {
        candidates: vec![cand(
            OPENCODEX,
            &ocx_cmd,
            &ocx_cmd,
            Some(writable_npm.clone()),
        )],
        also: vec![(OPENCODEX.to_owned(), ocx_bare.clone(), ocx_bare)],
        ..ProbeFacts::default()
    };
    let rows = crate::service::runtime_install::installs(&facts);
    let row = rows.iter().find(|r| r.row == OPENCODEX).unwrap();
    assert!(
        row.shadowed.is_empty(),
        "sibling npm shim pair must not shadow itself: {:?}",
        row.shadowed
    );

    // Unwritable Windows npm prefix is refused cleanly before npm runs.
    let mut ro_npm = writable_npm;
    ro_npm.writable = false;
    refused_by(
        classify(
            OPENCODEX,
            &cand(OPENCODEX, &ocx_cmd, &ocx_cmd, Some(ro_npm)),
        ),
        "cannot write",
    );

    // Native standalone `ocx.exe` on Windows is updatable when writable and refused when unwritable.
    let native_ocx = r"C:\Users\super\.local\bin\ocx.exe";
    let mut native_cand = cand(OPENCODEX, native_ocx, native_ocx, None);
    native_cand.version_text = "opencodex 2.100.12".to_owned();
    assert_eq!(
        classify(OPENCODEX, &native_cand),
        InstallKind::OpenCodexPackage {
            installer: "native",
            npm_prefix: None,
        }
    );
    native_cand.writable = Some(false);
    refused_by(classify(OPENCODEX, &native_cand), "cannot write");
    let sys_ocx = r"C:\Program Files\OpenCodex\ocx.exe";
    let mut sys_cand = cand(OPENCODEX, sys_ocx, sys_ocx, None);
    refused_by(classify(OPENCODEX, &sys_cand), "could not confirm");
    sys_cand.writable = Some(true);
    assert_eq!(
        classify(OPENCODEX, &sys_cand),
        InstallKind::OpenCodexPackage {
            installer: "native",
            npm_prefix: None,
        }
    );
}

/// Gap 6 on Windows: xAI `grok.exe` and standalone `omo.exe` self-update via `update`.
#[test]
fn windows_grok_and_omo_native_installs_self_update() {
    let grok = r"C:\Users\a\.grok\bin\grok.exe";
    assert_eq!(
        classify("grok", &cand("grok", grok, grok, None)),
        InstallKind::native(&["update"])
    );
    let omo = r"C:\Users\a\.local\bin\omo.exe";
    assert_eq!(
        classify("omo", &cand("omo", omo, omo, None)),
        InstallKind::native(&["update"])
    );
}

/// Gaps 1, 2, 4 on Windows: Bun globals, Vite+ globals, native `ocx.exe` plan/update, and the
/// real temp-file write probe (`dir_writable`).
#[test]
fn windows_bun_vite_plus_native_ocx_and_write_probe() {
    use crate::service::runtime_install::{BunFacts, VitePlusFacts};
    // Bun global on Windows.
    let mut claude = cand(
        "claude",
        r"C:\Users\a\.bun\bin\claude.exe",
        r"C:\Users\a\.bun\bin\claude.exe",
        None,
    );
    claude.bun = Some(BunFacts {
        root: r"C:\Users\a\.bun".to_owned(),
        root_real: r"C:\Users\a\.bun".to_owned(),
        bun: r"C:\Users\a\.bun\bin\bun.exe".to_owned(),
        link: String::new(),
        package_name: "@anthropic-ai/claude-code".to_owned(),
    });
    let bun_kind = classify("claude", &claude);
    assert_eq!(
        bun_kind,
        InstallKind::BunGlobal {
            root: r"C:\Users\a\.bun".to_owned(),
            bun: r"C:\Users\a\.bun\bin\bun.exe".to_owned(),
            package: "@anthropic-ai/claude-code",
            relink: None,
        }
    );
    let bun_upd = update_command(
        &install_of("claude", &claude.command, bun_kind),
        r"C:\Windows",
        "2.2.0",
    )
    .unwrap();
    assert_eq!(
        bun_upd.program,
        PathBuf::from(r"C:\Users\a\.bun\bin\bun.exe")
    );
    assert_eq!(
        bun_upd.args,
        ["add", "-g", "@anthropic-ai/claude-code@latest"]
            .map(OsString::from)
            .to_vec()
    );
    assert_eq!(
        bun_upd.env,
        [(
            OsString::from("BUN_INSTALL"),
            OsString::from(r"C:\Users\a\.bun")
        )]
    );

    // Vite+ global on Windows.
    let mut codex = cand(
        "codex",
        r"C:\Users\a\.vite-plus\bin\codex.exe",
        r"C:\Users\a\.vite-plus\bin\codex.exe",
        None,
    );
    codex.vite_plus = Some(VitePlusFacts {
        vp: r"C:\Users\a\.vite-plus\bin\vp.exe".to_owned(),
        package_name: "@openai/codex".to_owned(),
    });
    let vp_kind = classify("codex", &codex);
    assert_eq!(
        vp_kind,
        InstallKind::VitePlusGlobal {
            vp: r"C:\Users\a\.vite-plus\bin\vp.exe".to_owned(),
            package: "@openai/codex",
        }
    );
    let vp_upd = update_command(
        &install_of("codex", &codex.command, vp_kind),
        r"C:\Windows",
        "0.179.0",
    )
    .unwrap();
    assert_eq!(
        vp_upd.program,
        PathBuf::from(r"C:\Users\a\.vite-plus\bin\vp.exe")
    );
    assert_eq!(
        vp_upd.args,
        ["install", "-g", "@openai/codex@latest"]
            .map(OsString::from)
            .to_vec()
    );

    // Native Windows ocx.exe plan and update command.
    let mut ocx = install_of(
        OPENCODEX,
        r"C:\Users\a\.local\bin\ocx.exe",
        InstallKind::OpenCodexPackage {
            installer: "native",
            npm_prefix: None,
        },
    );
    ocx.version_text = "opencodex 2.100.12".to_owned();
    let plan = plan_command(&ocx, r"C:\Windows", "2.100.14");
    assert_eq!(
        plan.args,
        ["update", "--plan", "--json", "--version", "2.100.14"]
            .map(OsString::from)
            .to_vec()
    );
    let ocx_upd = update_command_with_plan(
        &ocx,
        r"C:\Windows",
        "2.100.14",
        Some("tok_0123456789abcdef"),
    )
    .unwrap();
    assert_eq!(
        ocx_upd.args,
        [
            "update",
            "--yes",
            "--json",
            "--version",
            "2.100.14",
            "--expect-plan",
            "tok_0123456789abcdef"
        ]
        .map(OsString::from)
        .to_vec()
    );

    // Real temp-file write probe verifies actual writability and leaves no probe file behind.
    let dir = tempfile::tempdir().unwrap();
    assert!(dir_writable(dir.path()));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(!dir_writable(&dir.path().join("missing")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ro = dir.path().join("readonly");
        std::fs::create_dir(&ro).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(!dir_writable(&ro));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Windows native Claude bundle under `versions\bundles\...` updates itself, and Windows probe
/// skips Grok `agent.exe` so Grok-only machines omit Cursor while real Cursor later on PATH is found.
#[cfg(unix)]
#[tokio::test]
async fn windows_claude_bundle_and_grok_cursor_skip() {
    // Claude native Windows bundle under versions\bundles\...
    let claude_cmd = r"C:\Users\u\.local\bin\claude.exe";
    let claude_bundle = r"C:\Users\u\.local\share\claude\versions\bundles\2.1.357@abc\claude.exe";
    assert_eq!(
        classify("claude", &cand("claude", claude_cmd, claude_bundle, None)),
        InstallKind::native(&["update"])
    );

    // Grok-only Windows machine: C:\...\.grok\bin\agent.exe produces NO cursor row.
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let grok_bin = root.join(".grok/bin");
    std::fs::create_dir_all(&grok_bin).unwrap();
    let grok_agent = grok_bin.join("agent.exe");
    crate::service::runtime_install::tests::exe(
        &grok_agent,
        "#!/bin/sh\necho 'grok 2.0.21 [unified]'\n",
    );
    let path_grok_only = std::env::join_paths([grok_bin.as_path()]).unwrap();
    let facts = probe_in(
        &path_grok_only,
        Some(OsStr::new(".EXE;.CMD")),
        None,
        &[],
        &[],
    )
    .await;
    let rows = crate::service::runtime_install::installs(&facts);
    assert!(
        rows.iter().all(|r| r.row != "cursor"),
        "Grok-only Windows machine must not emit a cursor row: {rows:#?}"
    );

    // Real Cursor Agent later on PATH after Grok's agent.exe is discovered, and its sibling
    // `cursor-agent.cmd` alias in the same install folder is not falsely treated as a shadowed copy.
    let cursor_dir = root.join("AppData/Local/cursor-agent");
    std::fs::create_dir_all(&cursor_dir).unwrap();
    let cursor_cmd = cursor_dir.join("agent.cmd");
    let cursor_alias_cmd = cursor_dir.join("cursor-agent.cmd");
    std::fs::write(&cursor_cmd, "@echo off\r\necho 2026.12.04-abc\r\n").unwrap();
    std::fs::write(&cursor_alias_cmd, "@echo off\r\necho 2026.12.04-abc\r\n").unwrap();
    let path_with_cursor =
        std::env::join_paths([grok_bin.as_path(), cursor_dir.as_path()]).unwrap();
    let facts = probe_in(
        &path_with_cursor,
        Some(OsStr::new(".EXE;.CMD")),
        None,
        &[],
        &[],
    )
    .await;
    let rows = crate::service::runtime_install::installs(&facts);
    let cursor = rows
        .iter()
        .find(|r| r.row == "cursor")
        .expect("real Cursor Agent later on PATH must be found");
    assert_eq!(cursor.command, cursor_cmd.display().to_string());
    assert!(
        cursor.shadowed.is_empty(),
        "sibling cursor-agent.cmd alias must not shadow agent.cmd: {:?}",
        cursor.shadowed
    );
    let why = cursor.refusal().expect("Windows .cmd cursor refusal");
    assert!(
        why.contains("updates itself on Windows") && !why.contains("updating another copy"),
        "{why}"
    );
}
