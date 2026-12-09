//! The Windows install kinds (pure) and the probe's path rules.

use super::*;
use crate::service::runtime_install::{Candidate, InstallKind, NpmFacts, Source};

fn cand(runtime: &str, command: &str, real: &str, npm: Option<NpmFacts>) -> Candidate {
    Candidate {
        runtime: runtime.to_owned(),
        source: Source::Path,
        command: command.to_owned(),
        real: real.to_owned(),
        version_text: "0.170.0".to_owned(),
        npm,
        desktop_cli: None,
        bun: None,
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
        writable: false,
    }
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
    let ocx = format!(r"{PREFIX}\ocx.cmd");
    assert_eq!(
        classify(
            OPENCODEX,
            &cand(OPENCODEX, &ocx, &ocx, Some(npm(PREFIX, true)))
        ),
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
