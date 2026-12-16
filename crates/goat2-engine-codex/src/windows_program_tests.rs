use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{
    NPM_NATIVE_CODEX_HINT, ProgramKind, WindowsLookupError, classify, resolve_bare_windows,
};

const NPM: &str = r"C:\Users\tester\AppData\Roaming\npm";
const PATHEXT: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC";
const NESTED: &str = r"node_modules\@openai\codex\node_modules\@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe";

fn at(dir: &str, rel: &str) -> String {
    format!(r"{dir}\{rel}")
}

/// What npm i -g @openai/codex leaves: three shims on PATH (no codex.exe) and the native binary
/// deep in the package.
fn npm_install(dir: &str) -> Vec<String> {
    vec![
        at(dir, "codex"),
        at(dir, "codex.cmd"),
        at(dir, "codex.ps1"),
        at(dir, r"node_modules\@openai\codex\package.json"),
        at(dir, NESTED),
    ]
}

fn lookup(
    files: &[String],
    name: &str,
    path: &str,
    pathext: Option<&str>,
) -> Result<PathBuf, WindowsLookupError> {
    let files: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    resolve_bare_windows(
        name,
        Some(OsStr::new(path)),
        pathext.map(OsStr::new),
        &|p: &Path| files.contains(p.to_str().unwrap()),
    )
}

fn found(path: &str) -> Result<PathBuf, WindowsLookupError> {
    Ok(PathBuf::from(path))
}

fn not_found(name: &str) -> Result<PathBuf, WindowsLookupError> {
    Err(WindowsLookupError::NotFound { name: name.into() })
}

fn script(path: &str) -> Result<PathBuf, WindowsLookupError> {
    Err(WindowsLookupError::Script {
        path: PathBuf::from(path),
    })
}

#[test]
fn fallback_enumeration_skips_relative_and_refused_scripts_and_deduplicates() {
    let files = [
        r"C:\one\codex.exe",
        r"C:\bad\codex.cmd",
        r"C:\two\codex.exe",
    ];
    let paths = super::fallback_candidates_windows(
        "codex",
        Some(OsStr::new(r#".;"C:\one";C:\bad;C:\one;C:\two"#)),
        Some(OsStr::new(PATHEXT)),
        "x86_64",
        &|p| {
            files
                .iter()
                .any(|f| p.to_string_lossy().eq_ignore_ascii_case(f))
        },
        &|_| None,
    );
    assert_eq!(
        paths,
        [
            PathBuf::from(r"C:\one\codex.EXE"),
            PathBuf::from(r"C:\two\codex.EXE")
        ]
    );
}

#[test]
fn bare_name_uses_pathext_in_path_order() {
    let mut files = npm_install(NPM);
    files.push(r"C:\tools\codex.exe".into());
    assert_eq!(
        lookup(&files, "codex", &format!(r"C:\tools;{NPM}"), Some(PATHEXT)),
        found(r"C:\tools\codex.exe"),
        "an earlier PATH entry's codex.exe wins over a later npm install"
    );
    let files = [r"C:\my tools\codex.exe".to_string()];
    assert_eq!(
        lookup(&files, "codex", r#" ;"C:\my tools" "#, None),
        found(r"C:\my tools\codex.exe"),
        "unset PATHEXT is .COM;.EXE;.BAT;.CMD; entries are trimmed and unquoted"
    );
    assert_eq!(
        lookup(&files, "codex", r"C:\my tools", Some(".exe;.cmd")),
        found(r"C:\my tools\codex.exe"),
        "lower-case PATHEXT entries count"
    );
    assert_eq!(
        lookup(&files, "codex.exe", r"C:\my tools", Some(PATHEXT)),
        found(r"C:\my tools\codex.exe"),
        "a name with a native extension is looked up as named"
    );
}

#[test]
fn relative_and_empty_path_entries_are_never_searched() {
    // The host's and the child's working folders differ, so a relative entry could check one
    // file and start another: only absolute entries count (std's own cwd and exe-folder
    // search never runs either, since a miss fails here).
    let files = [
        r".\codex.exe",
        r"bin\codex.exe",
        r"C:relative\codex.exe",
        r"\rooted\codex.exe",
        r"codex.exe",
    ]
    .map(String::from);
    assert_eq!(
        lookup(&files, "codex", r".;;bin;C:relative;\rooted", Some(PATHEXT)),
        not_found("codex")
    );
}

#[test]
fn scripts_are_refused_including_the_npm_shim() {
    assert_eq!(
        lookup(&npm_install(NPM), "codex", NPM, Some(PATHEXT)),
        script(&at(NPM, "codex.cmd")),
        "npm's codex.cmd is a script: never the sh shim, never the package's binary"
    );
    let other_installer = [r"C:\scoop\shims\codex.cmd", r"C:\later\codex.exe"].map(String::from);
    assert_eq!(
        lookup(
            &other_installer,
            "codex",
            r"C:\scoop\shims;C:\later",
            Some(PATHEXT)
        ),
        script(r"C:\scoop\shims\codex.cmd"),
        "the first hit decides, as on Windows; GOAT never starts a shell"
    );
    let bat = [r"C:\b\codex.bat".to_string()];
    assert_eq!(
        lookup(&bat, "codex", r"C:\b", Some(PATHEXT)),
        script(r"C:\b\codex.bat")
    );
    let ps1 = [r"C:\p\codex.ps1".to_string()];
    assert_eq!(
        lookup(&ps1, "codex", r"C:\p", Some(".PS1;.EXE")),
        script(r"C:\p\codex.ps1")
    );
    assert_eq!(
        lookup(&npm_install(NPM), "codex.cmd", NPM, Some(PATHEXT)),
        script(&at(NPM, "codex.cmd"))
    );
}

#[test]
fn malformed_pathext_entries_are_ignored() {
    let files = [
        r"C:\npm\codex.\..\evil.exe",
        r"C:\npm\codex.\..\EVIL.EXE",
        r"C:\npm\codex.\..\evil",
        r"C:\npm\codex.TOOLONGEXT",
    ]
    .map(String::from);
    assert_eq!(
        lookup(
            &files,
            "codex",
            r"C:\npm",
            Some(r"\..\evil.exe;.\..\evil;.TOOLONGEXT;.E-X;exe")
        ),
        not_found("codex"),
        "nothing valid left: the default list, which finds nothing here"
    );
    let files = [r"C:\npm\codex.exe".to_string()];
    assert_eq!(
        lookup(&files, "codex", r"C:\npm", Some(r"\..\x;.Exe")),
        found(r"C:\npm\codex.exe")
    );
}

#[test]
fn programs_are_classified_as_windows_reads_them() {
    for (program, kind) in [
        ("codex", ProgramKind::Bare),
        ("codex.exe", ProgramKind::Bare),
        (r"C:\tools\codex.exe", ProgramKind::Absolute),
        ("C:/tools/codex.exe", ProgramKind::Absolute),
        (r"\\server\share\codex.exe", ProgramKind::Absolute),
        (r"bin\codex.exe", ProgramKind::Relative),
        ("bin/codex.exe", ProgramKind::Relative),
        ("C:codex", ProgramKind::NotFullPath),
        ("C:tools\\codex.exe", ProgramKind::NotFullPath),
        (r"\tools\codex.exe", ProgramKind::Relative),
        ("/nonexistent/codex", ProgramKind::Relative),
    ] {
        assert_eq!(classify(program), kind, "{program}");
    }
}

#[test]
fn every_refusal_names_the_binary_path_way_out() {
    for error in [
        WindowsLookupError::NotFound {
            name: "codex".into(),
        },
        WindowsLookupError::Script {
            path: PathBuf::from(r"C:\b\codex.bat"),
        },
        WindowsLookupError::NotFullPath {
            program: "C:codex".into(),
        },
    ] {
        let text = error.to_string();
        assert!(
            text.contains("set the provider's binary path to the full path of a native codex.exe"),
            "{error:?}: {text}"
        );
    }
    let script = WindowsLookupError::Script {
        path: PathBuf::from(at(NPM, "codex.cmd")),
    }
    .to_string();
    assert!(script.contains(NPM_NATIVE_CODEX_HINT), "{script}");
    assert_eq!(
        NPM_NATIVE_CODEX_HINT,
        format!(r"%APPDATA%\npm\{NESTED}"),
        "the hint is where npm keeps the binary"
    );
}

/// Real Windows: a fresh scratch folder under the temp dir, removed again by the test.
#[cfg(windows)]
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("goat2-codex-npm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[cfg(windows)]
fn options_with_path(path: &Path) -> crate::engine::CodexEngineOptions {
    let mut options = crate::engine::CodexEngineOptions::default();
    options
        .env_set
        .push(("PATH".into(), path.as_os_str().to_owned()));
    options
}

#[cfg(windows)]
#[test]
fn default_uses_the_packaged_cli_only_when_path_cannot_supply_one() {
    let root = scratch("desktop");
    let bin = root.join("path");
    let package = root.join("installed package");
    let resources = package.join("app").join("resources");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&resources).unwrap();
    let packaged = resources.join("codex.exe");
    let resolve = || {
        let mut options = options_with_path(&bin);
        super::use_installed_fallback(&mut options, &[], || None, || Some(package.clone()));
        options.program
    };
    assert_eq!(resolve(), Path::new("codex"), "no CLI in the package");
    std::fs::write(&packaged, b"").unwrap();
    assert_eq!(resolve(), packaged, "desktop-only installation");
    std::fs::write(bin.join("codex.cmd"), b"@echo custom wrapper").unwrap();
    assert_eq!(resolve(), packaged, "a foreign script is never started");
    let mut options = options_with_path(&bin);
    super::use_installed_fallback(&mut options, &[], || None, || None);
    assert!(crate::probe::resolve_binary(&options.program, &options).is_none());
    std::fs::write(bin.join("codex.exe"), b"").unwrap();
    super::use_installed_fallback(
        &mut options,
        &[],
        || panic!("PATH should win"),
        || panic!("PATH should win"),
    );
    assert!(crate::probe::resolve_binary(&options.program, &options).is_some());
    std::fs::remove_dir_all(root).unwrap();
}

/// OpenAI's standalone installer's CLI comes before the desktop package's, and only after PATH
/// cannot supply one; a missing standalone file falls through to the package.
#[cfg(windows)]
#[test]
fn default_takes_the_standalone_install_before_the_desktop_package() {
    let root = scratch("standalone");
    let bin = root.join("path");
    let standalone = root
        .join("Local")
        .join("Programs")
        .join("OpenAI")
        .join("Codex")
        .join("bin")
        .join("codex.exe");
    let package = root.join("installed package");
    let packaged = package.join("app").join("resources").join("codex.exe");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(standalone.parent().unwrap()).unwrap();
    std::fs::create_dir_all(packaged.parent().unwrap()).unwrap();
    std::fs::write(&packaged, b"").unwrap();
    let resolve = || {
        let mut options = options_with_path(&bin);
        super::use_installed_fallback(
            &mut options,
            &[],
            || Some(standalone.clone()),
            || Some(package.clone()),
        );
        options.program
    };
    assert_eq!(resolve(), packaged, "no standalone file yet");
    std::fs::write(&standalone, b"").unwrap();
    assert_eq!(resolve(), standalone, "standalone before the package");
    std::fs::write(bin.join("codex.cmd"), b"@echo custom wrapper").unwrap();
    assert_eq!(resolve(), standalone, "a foreign script is never started");
    // A native codex.exe in a later PATH folder keeps PATH's answer (the script's refusal).
    let later = root.join("later");
    std::fs::create_dir_all(&later).unwrap();
    std::fs::write(later.join("codex.exe"), b"").unwrap();
    let mut options =
        options_with_path(Path::new(&format!("{};{}", bin.display(), later.display())));
    super::use_installed_fallback(
        &mut options,
        &[],
        || Some(standalone.clone()),
        || Some(package.clone()),
    );
    assert_eq!(options.program, Path::new("codex"), "a later native exe");
    std::fs::write(bin.join("codex.exe"), b"").unwrap();
    assert_eq!(resolve(), Path::new("codex"), "PATH wins");
    std::fs::remove_dir_all(root).unwrap();
}

/// Opt-in Windows smoke: no credentials, server, or model request. Exercise the same effective
/// instance options as the real probe and launch, with a PATH that contains only a wrapper.
#[cfg(windows)]
#[test]
#[ignore = "requires the registered Codex desktop app and no standalone Codex install"]
fn registered_desktop_cli_runs_without_a_provider_override() {
    let root = scratch("registered");
    std::fs::write(root.join("codex.cmd"), b"@exit /b 1").unwrap();
    let options = options_with_path(&root);
    let implicit = crate::engine::instance_options(&options, None);
    let explicit = goat2_engine_api::LaunchSpec {
        binary: Some(PathBuf::from("codex")),
        ..Default::default()
    };
    let overridden = crate::engine::instance_options(&options, Some(&explicit));
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(overridden.program, Path::new("codex"));
    let package = super::registered_desktop_root().expect("Codex desktop is installed");
    assert_eq!(implicit.program, package.join("app/resources/codex.exe"));
    let version = std::process::Command::new(implicit.program)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("codex-cli "));
}

/// Real Windows: an npm i -g @openai/codex tree on disk is refused by the spawn with the way out
/// (the native binary's npm location), and the probe reports no binary.
#[cfg(windows)]
#[test]
fn an_npm_install_on_disk_is_refused_with_the_native_path() {
    let root = scratch("install");
    let npm = root.join("npm");
    let native = npm.join(NESTED);
    std::fs::create_dir_all(native.parent().unwrap()).unwrap();
    std::fs::write(&native, b"").unwrap();
    for shim in ["codex", "codex.cmd", "codex.ps1"] {
        std::fs::write(npm.join(shim), b"").unwrap();
    }
    let spawn = crate::process::resolve_program(Path::new("codex"), Some(npm.as_os_str()), None);
    let probed = crate::probe::resolve_binary(Path::new("codex"), &options_with_path(&npm));
    let _ = std::fs::remove_dir_all(&root);
    let error = spawn.expect_err("codex.cmd is refused");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
    assert!(
        // The hit is spelled as PATHEXT lists it (codex.CMD): Windows names are case-insensitive.
        error
            .to_string()
            .to_lowercase()
            .contains(r"\npm\codex.cmd is a script"),
        "{error}"
    );
    assert!(error.to_string().contains(NPM_NATIVE_CODEX_HINT), "{error}");
    assert_eq!(probed, None);
}

/// Real Windows: a bare codex with a codex.exe on PATH is that file for the probe, and it is
/// what ChildProcess::spawn starts (a copy of this test binary, run with a filter that matches
/// nothing).
#[cfg(windows)]
#[tokio::test]
async fn a_codex_exe_on_path_is_resolved_and_started() {
    let root = scratch("exe");
    let tools = root.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let exe = tools.join("codex.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let resolved =
        crate::process::resolve_program(Path::new("codex"), Some(tools.as_os_str()), None);
    let probed = crate::probe::resolve_binary(Path::new("codex"), &options_with_path(&tools));
    let mut launch = crate::process::Launch::new("codex")
        .arg("--exact")
        .arg("no_such_test_in_the_copy");
    launch
        .env_set
        .push(("PATH".into(), tools.as_os_str().to_owned()));
    let status = match crate::process::ChildProcess::spawn(&launch) {
        Ok(mut child) => Ok(child.wait().await),
        Err(error) => Err(error.to_string()),
    };
    let _ = std::fs::remove_dir_all(&root);
    // Spelled as PATHEXT lists it (codex.EXE): the same file on a case-insensitive folder.
    let same = |path: &str| path.eq_ignore_ascii_case(&exe.display().to_string());
    let resolved = resolved.unwrap();
    assert!(same(&resolved.display().to_string()), "{resolved:?}");
    assert_eq!(
        probed.as_deref(),
        Some(resolved.display().to_string().as_str())
    );
    assert!(
        matches!(status, Ok(Some(ref s)) if s.success()),
        "the codex.exe on PATH ran: {status:?}"
    );
}

/// Real Windows: a codex.exe in the host's or the child's working folder is never started, and
/// a miss is an error (no bare name reaches std's own search).
#[cfg(windows)]
#[test]
fn a_codex_exe_in_a_working_folder_is_never_started() {
    let root = scratch("cwd");
    let child = root.join("child");
    std::fs::create_dir_all(child.join("bin")).unwrap();
    std::fs::write(child.join("codex.exe"), b"").unwrap();
    std::fs::write(child.join("bin").join("codex.exe"), b"").unwrap();
    let error = crate::process::resolve_program(
        Path::new("codex"),
        Some(OsStr::new(".;;bin")),
        Some(&child),
    )
    .err();
    let probed =
        crate::probe::resolve_binary(Path::new("codex"), &options_with_path(Path::new(".;bin")));
    let _ = std::fs::remove_dir_all(&root);
    let error = error.expect("a miss is an error");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    assert!(error.to_string().contains("binary path"), "{error}");
    assert_eq!(probed, None);
}

/// Real Windows: a drive-relative setting is refused by the spawn, and the probe reports no
/// binary for it.
#[cfg(windows)]
#[test]
fn a_drive_relative_setting_is_refused() {
    let root = scratch("drive");
    let spawn =
        crate::process::resolve_program(Path::new("C:codex"), Some(root.as_os_str()), None).err();
    let probed = crate::probe::resolve_binary(Path::new("C:codex"), &options_with_path(&root));
    let _ = std::fs::remove_dir_all(&root);
    let error = spawn.expect("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
    assert!(error.to_string().contains("binary path"), "{error}");
    assert_eq!(probed, None);
}

/// Lane P (2026-12-07): a fresh `npm i -g @openai/codex` on Windows is found through its shim's own
/// package; a script that is not that shim stays refused.
#[test]
fn npms_codex_shim_resolves_to_the_packages_native_binary_and_nothing_else_does() {
    let shim_text = r#"@ECHO off
"%_prog%"  "%dp0%\node_modules\@openai\codex\bin\codex.js" %*"#;
    let manifest = r#"{"name":"@openai/codex","version":"0.174.0"}"#;
    let files: BTreeSet<String> = npm_install(NPM).into_iter().collect();
    let run =
        |shim: &str, shim_body: &str, manifest_body: &str, arch: &str, files: &BTreeSet<String>| {
            let shim_path = PathBuf::from(shim);
            let shim = shim.to_owned();
            let shim_body = shim_body.to_owned();
            let manifest_body = manifest_body.to_owned();
            super::npm_native_codex(
                &shim_path,
                arch,
                &move |p: &Path| {
                    let p = p.to_str().unwrap();
                    if p == shim {
                        Some(shim_body.clone())
                    } else if p.ends_with(r"node_modules\@openai\codex\package.json") {
                        Some(manifest_body.clone())
                    } else {
                        None
                    }
                },
                &|p: &Path| files.contains(p.to_str().unwrap()),
            )
        };
    let cmd = at(NPM, "codex.cmd");
    assert_eq!(
        run(&cmd, shim_text, manifest, "x86_64", &files),
        Some(PathBuf::from(at(NPM, NESTED)))
    );
    // Another program named codex.cmd beside the folder: refused.
    assert_eq!(
        run(
            &cmd,
            "@echo off\r\nC:\\tools\\codex.exe %*",
            manifest,
            "x86_64",
            &files
        ),
        None
    );
    // A package.json naming another package: refused.
    assert_eq!(
        run(&cmd, shim_text, r#"{"name":"evil"}"#, "x86_64", &files),
        None
    );
    // No binary for this machine's CPU: refused.
    assert_eq!(run(&cmd, shim_text, manifest, "aarch64", &files), None);
    // A .bat or another name is never mapped.
    assert_eq!(
        run(&at(NPM, "codex.bat"), shim_text, manifest, "x86_64", &files),
        None
    );
    assert_eq!(
        run(&at(NPM, "other.cmd"), shim_text, manifest, "x86_64", &files),
        None
    );
}

/// Review r2: a hoisted platform package (Node resolves it beside the package) is found too, and a
/// script that only mentions the package in a comment is not npm's shim.
#[test]
fn a_hoisted_platform_package_is_found_and_a_comment_is_not_a_shim() {
    let shim_text =
        "@ECHO off\r\n\"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";
    let manifest = r#"{"name":"@openai/codex","version":"0.174.0"}"#;
    let hoisted =
        r"node_modules\@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe";
    let files: BTreeSet<String> = [at(NPM, "codex.cmd"), at(NPM, hoisted)]
        .into_iter()
        .collect();
    let read = |body: &'static str| {
        move |p: &Path| {
            let p = p.to_str().unwrap();
            if p.ends_with("codex.cmd") {
                Some(body.to_owned())
            } else if p.ends_with(r"node_modules\@openai\codex\package.json") {
                Some(manifest.to_owned())
            } else {
                None
            }
        }
    };
    let is_file = |p: &Path| files.contains(p.to_str().unwrap());
    let shim = PathBuf::from(at(NPM, "codex.cmd"));
    assert_eq!(
        super::npm_native_codex(&shim, "x86_64", &read(shim_text), &is_file),
        Some(PathBuf::from(at(NPM, hoisted)))
    );
    let comment = "@echo off\r\nREM node_modules\\@openai\\codex\\bin\\codex.js\r\nC:\\tools\\codex.exe %*\r\n";
    assert_eq!(
        super::npm_native_codex(&shim, "x86_64", &read(comment), &is_file),
        None
    );
}

#[test]
fn only_a_verified_broken_npm_install_can_fall_through_a_first_script() {
    let files = [at(NPM, "codex.cmd"), at(r"C:\native", "codex.exe")];
    let path = format!(r"{NPM};C:\native");
    let find = |body: &str| {
        super::fallback_candidates_windows(
            "codex",
            Some(OsStr::new(&path)),
            None,
            "x86_64",
            &|p| files.iter().any(|file| p == Path::new(file)),
            &|p| {
                Some(
                    if p == Path::new(&files[0]) {
                        body
                    } else {
                        r#"{"name":"@openai/codex"}"#
                    }
                    .into(),
                )
            },
        )
    };
    assert!(find("unknown wrapper").is_empty());
    assert_eq!(
        find(r#""%dp0%\node_modules\@openai\codex\bin\codex.js" %*"#),
        [PathBuf::from(&files[1])]
    );
}
