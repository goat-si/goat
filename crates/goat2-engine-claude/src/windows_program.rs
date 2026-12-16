//! Finding Claude Code on Windows, where std appends only `.exe` to a bare name.
//!
//! Measured on a clean Windows machine (Devin, Windows Server 2022, 2026-12-07, lane P):
//! `npm i -g @anthropic-ai/claude-code` (2.1.337) leaves only shims on PATH (`claude`, `claude.cmd`,
//! `claude.ps1`); `claude.cmd` starts `<prefix>\node_modules\@anthropic-ai\claude-code\bin\claude.exe`
//! directly. Claude's native installer puts `claude.exe` in `%USERPROFILE%\.local\bin` and does not add
//! that folder to PATH. std's own search finds neither, so an installed Claude Code read as "not
//! installed". GOAT starts no shell, so a shim is followed only to the package binary it names.

use goat2_engine_api::windows_shim::{self, ShimLaunch};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

const PACKAGE_BINARY: &str = r"node_modules\@anthropic-ai\claude-code\bin\claude.exe";

fn is_separator(c: char) -> bool {
    c == '\\' || c == '/'
}

fn is_absolute(text: &str) -> bool {
    let b = text.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    (b.len() >= 2 && sep(b[0]) && sep(b[1]))
        || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && sep(b[2]))
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with(is_separator) {
        format!("{dir}{name}")
    } else {
        format!("{dir}\\{name}")
    }
}

fn extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let raw = pathext.map(OsStr::to_string_lossy).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for entry in raw.split(';') {
        let entry = entry.trim();
        let ok = entry.strip_prefix('.').is_some_and(|rest| {
            (1..=8).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        let ext = entry.to_ascii_lowercase();
        if ok && !out.contains(&ext) {
            out.push(ext);
        }
    }
    if out.is_empty() {
        [".com", ".exe", ".bat", ".cmd"].map(String::from).to_vec()
    } else {
        out
    }
}

/// The Claude Code binary for the bare name `claude`: prefer a native `.exe`/`.com`,
/// then npm's `claude.cmd` shim followed to the package binary it names (the shim
/// must name it and `package.json` must be `@anthropic-ai/claude-code`); else the native installer's
/// `<home>\.local\bin\claude.exe`. None: nothing GOAT can start (std's own lookup then decides).
pub fn resolve_claude(
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
    home: Option<&str>,
    read: &dyn Fn(&Path) -> Option<String>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let exts = extensions(pathext);
    let path = path.map(OsStr::to_string_lossy).unwrap_or_default();
    let mut npm = None;
    for entry in goat2_engine_api::path_env::split_windows(&path) {
        let entry = entry.trim().trim_matches('"');
        if !is_absolute(entry) {
            continue;
        }
        for ext in &exts {
            for spelled in [ext.clone(), ext.to_ascii_uppercase()] {
                let hit = PathBuf::from(join(entry, &format!("claude{spelled}")));
                if !is_file(&hit) {
                    continue;
                }
                match ext.as_str() {
                    ".exe" | ".com" => return Some(hit),
                    ".cmd" | ".bat" if npm.is_none() => {
                        let files = windows_shim::Files { read, is_file };
                        if let Some(launch @ ShimLaunch::Program(_)) =
                            windows_shim::resolve(hit.to_str()?, Some(&path), None, &[], &files)
                            && vendor_target(entry, &launch, read)
                        {
                            npm = Some(launch.into_parts().0);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if npm.is_some() {
        return npm;
    }
    let native = PathBuf::from(join(home?, r".local\bin\claude.exe"));
    is_file(&native).then_some(native)
}

/// Keep the original Claude package identity check even for npm's Node-backed CLI.
fn vendor_target(dir: &str, launch: &ShimLaunch, read: &dyn Fn(&Path) -> Option<String>) -> bool {
    let (target, expected) = match launch {
        ShimLaunch::Program(binary) => (binary, PACKAGE_BINARY),
        ShimLaunch::Node { script, .. } => {
            (script, r"node_modules\@anthropic-ai\claude-code\cli.js")
        }
    };
    target
        .as_os_str()
        .eq_ignore_ascii_case(OsStr::new(&join(dir, expected)))
        && read(Path::new(&join(
            dir,
            r"node_modules\@anthropic-ai\claude-code\package.json",
        )))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|manifest| manifest["name"] == "@anthropic-ai/claude-code")
}

/// Resolve again at spawn time. Never pass an unverified batch file to std.
pub(crate) fn command_parts(
    program: &Path,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> std::io::Result<(PathBuf, Vec<OsString>)> {
    let ext = program.extension().and_then(OsStr::to_str).unwrap_or("");
    if !["cmd", "bat", "ps1"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return Ok((program.to_owned(), Vec::new()));
    }
    let invalid =
        || std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid Claude CLI shim");
    let launch = windows_shim::resolve_on_host(program, path, pathext).ok_or_else(invalid)?;
    if program
        .file_stem()
        .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new("claude")))
    {
        let dir = program
            .parent()
            .and_then(Path::to_str)
            .ok_or_else(invalid)?;
        if !vendor_target(dir, &launch, &read_head) {
            return Err(invalid());
        }
    }
    Ok(launch.into_parts())
}

#[cfg(windows)]
pub(crate) fn with_native_install(
    found: impl Iterator<Item = PathBuf>,
    program: &Path,
    profile: Option<OsString>,
) -> std::vec::IntoIter<PathBuf> {
    let mut paths: Vec<_> = found.collect();
    if program
        .as_os_str()
        .eq_ignore_ascii_case(OsStr::new("claude"))
        && let Some(native) = goat2_engine_api::windows_installs::installed_cli(
            "claude",
            &|_| profile.as_ref()?.to_str().map(str::to_owned),
            &Path::is_file,
        )
    {
        paths.retain(|path| path != program);
        if !paths
            .iter()
            .any(|p| p.as_os_str().eq_ignore_ascii_case(native.as_os_str()))
        {
            paths.push(native);
        }
    }
    paths.into_iter()
}

/// [resolve_claude] with this host's PATHEXT, profile folder and files.
#[must_use]
pub fn resolve_on_host(child_path: Option<&OsStr>) -> Option<PathBuf> {
    let pathext = std::env::var_os("PATHEXT");
    let home = std::env::var("USERPROFILE").ok().filter(|h| !h.is_empty());
    let host_path = std::env::var_os("PATH");
    resolve_claude(
        child_path.or(host_path.as_deref()),
        pathext.as_deref(),
        home.as_deref(),
        &read_head,
        &|p: &Path| p.is_file(),
    )
}

fn read_head(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut head)
        .ok()?;
    Some(String::from_utf8_lossy(&head).into_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    const PREFIX: &str = r"C:\hostedtoolcache\node\24.22.2\x64";
    const HOME: &str = r"C:\Users\Administrator";
    const SHIM: &str = "@ECHO off\r\nGOTO start\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe\"   %*\r\n";
    const MANIFEST: &str = r#"{"name":"@anthropic-ai/claude-code","version":"2.1.337"}"#;

    fn run(files: &BTreeMap<String, String>, path: &str) -> Option<PathBuf> {
        let names: BTreeSet<&str> = files.keys().map(String::as_str).collect();
        resolve_claude(
            Some(OsStr::new(path)),
            Some(OsStr::new(".COM;.EXE;.BAT;.CMD;.VBS")),
            Some(HOME),
            &|p: &Path| files.get(p.to_str().unwrap()).cloned(),
            &|p: &Path| names.contains(p.to_str().unwrap()),
        )
    }

    fn npm_install() -> BTreeMap<String, String> {
        [
            (join(PREFIX, "claude"), String::new()),
            (join(PREFIX, "claude.cmd"), SHIM.to_owned()),
            (join(PREFIX, "claude.ps1"), String::new()),
            (
                join(
                    PREFIX,
                    r"node_modules\@anthropic-ai\claude-code\package.json",
                ),
                MANIFEST.to_owned(),
            ),
            (join(PREFIX, PACKAGE_BINARY), String::new()),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn cli_path_node_launch_keeps_the_entry_point_and_checks_the_package() {
        let mut files = npm_install();
        let script = join(PREFIX, r"node_modules\@anthropic-ai\claude-code\cli.js");
        let shim = join(PREFIX, "claude.cmd");
        files.insert(shim.clone(), "SET \"_prog=node\"\r\n\"%_prog%\" \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*".into());
        files.insert(script.clone(), String::new());
        files.insert(r"C:\tools\node.exe".into(), String::new());
        let read = |path: &Path| files.get(path.to_str()?).cloned();
        let launch = windows_shim::resolve(
            &shim,
            Some(r"C:\tools"),
            Some(".CMD"),
            &[],
            &windows_shim::Files {
                read: &read,
                is_file: &|p| read(p).is_some(),
            },
        )
        .unwrap();
        assert!(vendor_target(PREFIX, &launch, &read));
        assert!(!vendor_target(PREFIX, &launch, &|_| Some(
            r#"{"name":"foreign"}"#.into()
        )));
        assert_eq!(
            launch.into_parts(),
            (
                PathBuf::from(r"C:\tools\node.exe"),
                vec![OsString::from(script)]
            )
        );
    }

    /// The clean machine's npm install: claude.cmd is followed to the package's claude.exe.
    #[test]
    fn an_npm_install_is_found_through_its_shim() {
        assert_eq!(
            run(&npm_install(), PREFIX),
            Some(PathBuf::from(join(PREFIX, PACKAGE_BINARY)))
        );
    }

    #[test]
    fn a_native_exe_first_on_path_wins_and_a_foreign_script_is_not_followed() {
        let mut files = npm_install();
        files.insert(r"C:\tools\claude.exe".into(), String::new());
        assert_eq!(
            run(&files, &format!(r"C:\tools;{PREFIX}")),
            Some(PathBuf::from(r"C:\tools\claude.exe"))
        );
        let mut foreign = npm_install();
        foreign.insert(
            join(PREFIX, "claude.cmd"),
            "@echo off\r\nC:\\x\\claude.exe %*".into(),
        );
        assert_eq!(run(&foreign, PREFIX), None);
        let mut renamed = npm_install();
        renamed.insert(
            join(
                PREFIX,
                r"node_modules\@anthropic-ai\claude-code\package.json",
            ),
            r#"{"name":"evil"}"#.into(),
        );
        assert_eq!(run(&renamed, PREFIX), None);
    }

    #[test]
    fn cli_path_native_precedes_npm_and_a_foreign_shim_cannot_hide_an_install() {
        let mut files = npm_install();
        files.insert(r"C:\next\claude.exe".into(), String::new());
        assert_eq!(
            run(&files, &format!(r"{PREFIX};C:\next")),
            Some(PathBuf::from(r"C:\next\claude.exe"))
        );
        files.insert(join(PREFIX, "claude.cmd"), "echo foreign".into());
        files.insert(join(HOME, r".local\bin\claude.exe"), String::new());
        assert_eq!(
            run(&files, PREFIX),
            Some(PathBuf::from(join(HOME, r".local\bin\claude.exe")))
        );
    }

    /// The native installer's claude.exe, which it leaves off PATH, is still found.
    #[test]
    fn the_native_install_off_path_is_found_in_the_profile() {
        let mut files = BTreeMap::new();
        files.insert(join(HOME, r".local\bin\claude.exe"), String::new());
        assert_eq!(
            run(&files, r"C:\Windows\system32"),
            Some(PathBuf::from(join(HOME, r".local\bin\claude.exe")))
        );
        assert_eq!(run(&BTreeMap::new(), r"C:\Windows\system32"), None);
    }
}
