//! Finding Claude Code on Windows, where std appends only `.exe` to a bare name.
//!
//! Measured on a clean Windows machine (Devin, Windows Server 2022, 2026-12-07, lane P):
//! `npm i -g @anthropic-ai/claude-code` (2.1.337) leaves only shims on PATH (`claude`, `claude.cmd`,
//! `claude.ps1`); `claude.cmd` starts `<prefix>\node_modules\@anthropic-ai\claude-code\bin\claude.exe`
//! directly. Claude's native installer puts `claude.exe` in `%USERPROFILE%\.local\bin` and does not add
//! that folder to PATH. std's own search finds neither, so an installed Claude Code read as "not
//! installed". GOAT starts no shell, so a shim is followed only to the package binary it names.

use std::ffi::OsStr;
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

/// The Claude Code binary for the bare name `claude`: the first PATH hit by PATHEXT when it is a
/// native `.exe`/`.com`; npm's `claude.cmd` shim followed to the package binary it names (the shim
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
    for entry in path.split(';') {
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
                    ".cmd" => {
                        if let Some(binary) = npm_package_binary(entry, &hit, read, is_file) {
                            return Some(binary);
                        }
                    }
                    _ => {}
                }
                // The first hit is what Windows runs: one GOAT cannot start is refused, never
                // swapped for another install (std's own lookup then decides, as before).
                return None;
            }
        }
    }
    let native = PathBuf::from(join(home?, r".local\bin\claude.exe"));
    is_file(&native).then_some(native)
}

fn npm_package_binary(
    dir: &str,
    shim: &Path,
    read: &dyn Fn(&Path) -> Option<String>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let starts_claude = read(shim)
        .and_then(|body| npm_cmd_shim_target(&body))
        .is_some_and(|target| target == "node_modules/@anthropic-ai/claude-code/bin/claude.exe");
    if !starts_claude {
        return None;
    }
    let manifest: serde_json::Value = serde_json::from_str(&read(Path::new(&join(
        dir,
        r"node_modules\@anthropic-ai\claude-code\package.json",
    )))?)
    .ok()?;
    if manifest.get("name").and_then(serde_json::Value::as_str) != Some("@anthropic-ai/claude-code")
    {
        return None;
    }
    let binary = PathBuf::from(join(dir, PACKAGE_BINARY));
    is_file(&binary).then_some(binary)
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
