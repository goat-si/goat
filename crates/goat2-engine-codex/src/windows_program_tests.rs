use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::resolve_windows_program;

const NPM: &str = "/Users/tester/AppData/Roaming/npm";
const PATHEXT: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC";
const NESTED_0174: &str = "node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe";

/// A fake file tree: the files that exist.
fn tree(files: &[String]) -> impl Fn(&Path) -> bool {
    let files: BTreeSet<PathBuf> = files.iter().map(PathBuf::from).collect();
    move |path: &Path| files.contains(path)
}

/// What `npm i -g @openai/codex` writes into the npm folder: three shims, no codex.exe.
fn npm_shims(dir: &str) -> Vec<String> {
    ["codex", "codex.cmd", "codex.ps1"]
        .iter()
        .map(|name| format!("{dir}/{name}"))
        .collect()
}

fn resolve(path: &str, pathext: Option<&str>, arch: &str, files: &[String]) -> Option<PathBuf> {
    resolve_windows_program(
        Path::new("codex"),
        Some(OsStr::new(path)),
        pathext.map(OsStr::new),
        arch,
        &tree(files),
    )
}

#[test]
fn npm_shim_starts_the_native_codex_of_the_0174_layout() {
    let mut files = npm_shims(NPM);
    files.push(format!("{NPM}/{NESTED_0174}"));
    let path = format!("/Windows/system32;{NPM}");
    assert_eq!(
        resolve(&path, Some(PATHEXT), "x86_64", &files),
        Some(PathBuf::from(format!("{NPM}/{NESTED_0174}"))),
        "the native binary inside the package, never the extensionless sh shim or codex.cmd"
    );
}

#[test]
fn npm_shim_starts_the_native_codex_of_older_and_hoisted_layouts() {
    let older =
        format!("{NPM}/node_modules/@openai/codex/vendor/x86_64-pc-windows-msvc/codex/codex.exe");
    let mut files = npm_shims(NPM);
    files.push(older.clone());
    assert_eq!(
        resolve(NPM, Some(PATHEXT), "x86_64", &files),
        Some(PathBuf::from(older))
    );

    let hoisted = format!(
        "{NPM}/node_modules/@openai/codex-win32-arm64/vendor/aarch64-pc-windows-msvc/bin/codex.exe"
    );
    let mut files = npm_shims(NPM);
    files.push(hoisted.clone());
    assert_eq!(
        resolve(NPM, Some(PATHEXT), "aarch64", &files),
        Some(PathBuf::from(hoisted))
    );
}

#[test]
fn bare_name_uses_pathext_in_path_order() {
    // An earlier PATH entry's codex.exe wins over a later npm install.
    let mut files = npm_shims(NPM);
    files.push(format!("{NPM}/{NESTED_0174}"));
    files.push("/tools/codex.exe".into());
    let path = format!("/tools;{NPM}");
    assert_eq!(
        resolve(&path, Some(PATHEXT), "x86_64", &files),
        Some(PathBuf::from("/tools/codex.exe"))
    );
    // Unset PATHEXT is .COM;.EXE;.BAT;.CMD; entries are trimmed and unquoted.
    let files = vec!["/my tools/codex.exe".to_string()];
    assert_eq!(
        resolve(" ;\"/my tools\" ", None, "x86_64", &files),
        Some(PathBuf::from("/my tools/codex.exe"))
    );
    // Lower-case PATHEXT entries without dots still count.
    assert_eq!(
        resolve("/my tools", Some("exe;cmd"), "x86_64", &files),
        Some(PathBuf::from("/my tools/codex.exe"))
    );
}

#[test]
fn a_shim_without_its_package_is_started_as_found() {
    // codex.cmd from another installer: std starts .cmd through cmd.exe, as v1 did.
    let files = vec![
        "/scoop/shims/codex.cmd".to_string(),
        "/later/codex.exe".to_string(),
    ];
    assert_eq!(
        resolve("/scoop/shims;/later", Some(PATHEXT), "x86_64", &files),
        Some(PathBuf::from("/scoop/shims/codex.cmd"))
    );
}

#[test]
fn explicit_paths_and_misses_are_left_to_the_caller() {
    let files = vec![format!("{NPM}/codex.exe")];
    for program in [format!("{NPM}/codex"), "C:codex".into(), String::new()] {
        assert_eq!(
            resolve_windows_program(
                Path::new(&program),
                Some(OsStr::new(NPM)),
                Some(OsStr::new(PATHEXT)),
                "x86_64",
                &tree(&files),
            ),
            None,
            "{program:?}"
        );
    }
    assert_eq!(resolve("/empty", Some(PATHEXT), "x86_64", &files), None);
    // A name with a PATHEXT extension is looked up as named.
    assert_eq!(
        resolve_windows_program(
            Path::new("codex.exe"),
            Some(OsStr::new(NPM)),
            Some(OsStr::new(PATHEXT)),
            "x86_64",
            &tree(&files),
        ),
        Some(PathBuf::from(format!("{NPM}/codex.exe")))
    );
}

/// Real Windows: an npm i -g @openai/codex tree on disk; every spawn and the probe pick the
/// native codex.exe for a bare codex.
#[cfg(windows)]
#[test]
fn npm_install_on_disk_resolves_for_spawn_and_probe() {
    let root = std::env::temp_dir().join(format!("goat2-codex-npm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let npm = root.join("npm");
    let triple = match std::env::consts::ARCH {
        "aarch64" => ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
        _ => ("codex-win32-x64", "x86_64-pc-windows-msvc"),
    };
    let native = npm
        .join("node_modules")
        .join("@openai")
        .join("codex")
        .join("node_modules")
        .join("@openai")
        .join(triple.0)
        .join("vendor")
        .join(triple.1)
        .join("bin")
        .join("codex.exe");
    std::fs::create_dir_all(native.parent().unwrap()).unwrap();
    std::fs::write(&native, b"").unwrap();
    for shim in ["codex", "codex.cmd", "codex.ps1"] {
        std::fs::write(npm.join(shim), b"").unwrap();
    }
    let resolved = crate::process::resolve_program(Path::new("codex"), Some(npm.as_os_str()), None);
    let mut options = crate::engine::CodexEngineOptions::default();
    options
        .env_set
        .push(("PATH".into(), npm.as_os_str().to_owned()));
    let probed = crate::probe::resolve_binary(Path::new("codex"), &options);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(resolved.unwrap(), native);
    assert_eq!(probed, Some(native.display().to_string()));
}
