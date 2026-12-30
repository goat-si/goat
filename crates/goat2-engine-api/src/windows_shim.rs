//! Following npm's Windows command shims without a shell (fuck-powershell
//! `npm-global-install-is-only-shims`).
//!
//! `npm i -g <package>` on Windows puts only shims on PATH: `<name>` (for sh), `<name>.cmd` and
//! `<name>.ps1`. std appends only `.exe` to a bare name, so such a CLI read as not installed; started
//! by the full path of its `.cmd`, std runs it through `cmd.exe`. [resolve] reads npm's cmd-shim (npm
//! 7 and later) and returns what it starts: the native `.exe` it names, or `node.exe` with the
//! JavaScript entry as the first argument (cmd-shim's own choice of Node: `node.exe` beside the shim,
//! else the first `node.exe` on PATH). Anything else returns None and std decides, as before.
//!
//! Only absolute PATH folders are searched, so the file checked is the file started whatever the
//! child's working folder. Paths are Windows strings joined with `\`, so the tests run on every OS.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// What a Windows launch of a program really starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimLaunch {
    /// A native program, started as is.
    Program(PathBuf),
    /// A Node script: `node` with `script` as its first argument.
    Node { node: PathBuf, script: PathBuf },
}

impl ShimLaunch {
    /// The program std is handed and the arguments that go before the caller's own.
    pub fn into_parts(self) -> (PathBuf, Vec<OsString>) {
        match self {
            Self::Program(program) => (program, Vec::new()),
            Self::Node { node, script } => (node, vec![script.into_os_string()]),
        }
    }
}

/// The file system as [resolve] sees it.
pub struct Files<'a> {
    pub read: &'a dyn Fn(&Path) -> Option<String>,
    pub is_file: &'a dyn Fn(&Path) -> bool,
}

fn is_separator(c: char) -> bool {
    c == '\\' || c == '/'
}

fn is_absolute(text: &str) -> bool {
    crate::path_env::windows_absolute(text)
}

/// Whether `text` names an absolute Windows folder or file, a UNC share written with forward slashes
/// (`//server/share`) included. [resolve] itself follows only what [crate::path_env::windows_absolute]
/// accepts.
pub fn names_absolute_path(text: &str) -> bool {
    is_absolute(text) || text.starts_with("//")
}

/// `name` below the Windows folder `dir`, with one separator between them.
pub fn join_windows_path(dir: &str, name: &str) -> String {
    if dir.ends_with(is_separator) {
        format!("{dir}{name}")
    } else {
        format!("{dir}\\{name}")
    }
}

/// The upper-cased extension of the last path component (`.CMD`); a leading dot alone is none.
fn extension(path: &str) -> Option<String> {
    let base = &path[path.rfind(is_separator).map_or(0, |i| i + 1)..];
    match base.rfind('.') {
        Some(0) | None => None,
        Some(i) => Some(base[i..].to_ascii_uppercase()),
    }
}

/// PATHEXT's well-formed entries (a dot and 1-8 letters or digits), upper-cased, once each; none
/// left is Windows' default.
pub fn path_extensions(pathext: Option<&str>) -> Vec<String> {
    let mut parsed: Vec<String> = Vec::new();
    for entry in pathext.unwrap_or_default().split(';') {
        let entry = entry.trim();
        let well_formed = entry.strip_prefix('.').is_some_and(|rest| {
            (1..=8).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        let ext = entry.to_ascii_uppercase();
        if well_formed && !parsed.contains(&ext) {
            parsed.push(ext);
        }
    }
    if parsed.is_empty() {
        [".COM", ".EXE", ".BAT", ".CMD"].map(String::from).to_vec()
    } else {
        parsed
    }
}

/// The absolute folders of a Windows PATH value, in order.
fn absolute_folders(path: Option<&str>) -> Vec<String> {
    crate::path_env::split_windows(path.unwrap_or_default())
        .into_iter()
        .map(|entry| entry.trim().to_owned())
        .filter(|entry| is_absolute(entry))
        .collect()
}

/// What Windows starts for `program` with this PATH and PATHEXT, when that is an npm shim GOAT can
/// follow and std's own launch would not start a native program. None: leave it to std.
///
/// A bare name is changed only where std fails: std looks for `<name>.exe` in every PATH folder
/// (relative ones included) and in its own folders (`std_folders`: the host's program folder, the
/// system folders and the host's PATH), and any hit there is std's, so a `.cmd` in an earlier
/// folder never displaces an `.exe` std would have started. Otherwise the absolute PATH folders are
/// searched with each PATHEXT extension and the first usable hit counts; a `.ps1` hit (PATHEXT listing
/// `.PS1` before `.CMD`) is read through the `.cmd` npm writes next to it, since Windows starts a
/// `.ps1` only through PowerShell. A bare name with its own extension
/// is std's. An absolute path std would start as `<path>.exe` is std's; otherwise an absolute
/// `.cmd`/`.bat` is read as it is, and an absolute `.ps1` or extensionless path through the `.cmd`
/// npm writes next to it. A relative or drive-relative program is left to std.
pub fn resolve(
    program: &str,
    path: Option<&str>,
    pathext: Option<&str>,
    std_folders: &[String],
    files: &Files<'_>,
) -> Option<ShimLaunch> {
    if program.is_empty() {
        return None;
    }
    if is_absolute(program) {
        // std starts `<program>.exe` when it exists, whatever `<program>` ends in (Rust's
        // Windows `resolve_exe` for a path; Terra r2 of R-FP-6): that launch stays std's.
        if (files.is_file)(Path::new(&format!("{program}.exe"))) {
            return None;
        }
        let shim = match extension(program).as_deref() {
            Some(".CMD" | ".BAT") => program.to_owned(),
            Some(".PS1") => {
                let stem = &program[..program.len() - 4];
                [format!("{stem}.cmd"), format!("{stem}.CMD")]
                    .into_iter()
                    .find(|shim| (files.is_file)(Path::new(shim)))?
            }
            None => format!("{program}.cmd"),
            _ => return None,
        };
        if !(files.is_file)(Path::new(&shim)) {
            return None;
        }
        return follow_cmd_shim(&shim, path, files);
    }
    if program.contains(is_separator) || program.contains(':') {
        return None;
    }
    if extension(program).is_some() {
        return None;
    }
    let native = format!("{program}.exe");
    let std_starts_native = crate::path_env::split_windows(path.unwrap_or_default())
        .into_iter()
        .map(|entry| entry.trim().to_owned())
        .chain(std_folders.iter().cloned())
        .filter(|folder| !folder.is_empty())
        .any(|folder| (files.is_file)(Path::new(&join_windows_path(&folder, &native))));
    if std_starts_native {
        return None;
    }
    shim_hits(program, path, pathext, files)
        .next()
        .map(|(_, launch)| launch)
}

// A hit must resolve to a launch, not merely exist. Return the absolute shim
// spelling too: callers pin it for later resolution with the same child PATH,
// so two distinct Node scripts never collapse to one node.exe candidate.
fn shim_hits<'a>(
    program: &str,
    path: Option<&'a str>,
    pathext: Option<&str>,
    files: &'a Files<'_>,
) -> impl Iterator<Item = (PathBuf, ShimLaunch)> + 'a {
    let names: Vec<_> = path_extensions(pathext)
        .into_iter()
        .filter(|ext| matches!(ext.as_str(), ".CMD" | ".BAT" | ".COM" | ".PS1"))
        .flat_map(|ext| {
            [
                format!("{program}{ext}"),
                format!("{program}{}", ext.to_ascii_lowercase()),
            ]
        })
        .collect();
    absolute_folders(path)
        .into_iter()
        .flat_map(move |dir| {
            names
                .clone()
                .into_iter()
                .map(move |name| join_windows_path(&dir, &name))
        })
        .filter_map(move |hit| {
            if !(files.is_file)(Path::new(&hit)) {
                return None;
            }
            let shim = match extension(&hit).as_deref() {
                Some(".COM") => {
                    return Some((PathBuf::from(&hit), ShimLaunch::Program(hit.into())));
                }
                Some(".PS1") => {
                    let stem = &hit[..hit.len() - 4];
                    [format!("{stem}.cmd"), format!("{stem}.CMD")]
                        .into_iter()
                        .find(|c| (files.is_file)(Path::new(c)))?
                }
                _ => hit,
            };
            let launch = resolve(&shim, path, None, &[], files)?;
            Some((PathBuf::from(shim), launch))
        })
}

/// Native .exe precedence matches the original bare launcher. Only npm shims
/// with known targets are eligible after native failures.
#[cfg(windows)]
pub(crate) fn candidates_on_host(
    program: &Path,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> Vec<PathBuf> {
    windows_candidates(
        program,
        path.and_then(OsStr::to_str),
        pathext.and_then(OsStr::to_str),
        crate::windows_installs::host_std_folders(),
        &Files {
            read: &read_head,
            is_file: &Path::is_file,
        },
    )
}

#[cfg(any(windows, test))]
fn windows_candidates(
    program: &Path,
    path: Option<&str>,
    pathext: Option<&str>,
    std_folders: Vec<String>,
    files: &Files<'_>,
) -> Vec<PathBuf> {
    let Some(name) = program
        .to_str()
        .filter(|n| !n.is_empty() && !n.contains(['/', '\\', ':']))
    else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut paths = Vec::new();
    let mut add = |file: PathBuf| {
        if seen.insert(std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone())) {
            paths.push(file);
        }
    };
    let ext = extension(name);
    if ext.is_none() || matches!(ext.as_deref(), Some(".EXE" | ".COM")) {
        let file = if ext.is_some() {
            name.to_owned()
        } else {
            format!("{name}.exe")
        };
        for dir in absolute_folders(path)
            .into_iter()
            .chain(std_folders.into_iter().filter(|dir| is_absolute(dir)))
        {
            let hit = PathBuf::from(join_windows_path(&dir, &file));
            if (files.is_file)(&hit) {
                add(hit);
            }
        }
    }
    if ext.is_none() {
        for (shim, _) in shim_hits(name, path, pathext, files) {
            add(shim);
        }
    }
    paths
}

/// The launch an npm cmd-shim at `shim` performs, when the shim is npm's and its target exists.
fn follow_cmd_shim(shim: &str, path: Option<&str>, files: &Files<'_>) -> Option<ShimLaunch> {
    let dir = &shim[..shim.rfind(is_separator)?];
    let body = (files.read)(Path::new(shim))?;
    let (target, runs_prog) = cmd_shim_target(&body)?;
    let script = join_windows_path(dir, &target);
    if !(files.is_file)(Path::new(&script)) {
        return None;
    }
    if !runs_prog {
        return matches!(extension(&target).as_deref(), Some(".EXE" | ".COM"))
            .then(|| ShimLaunch::Program(PathBuf::from(script)));
    }
    // `"%_prog%"` is Node only when the shim set it so (cmd-shim writes `SET "_prog=node"` for a
    // `#!/usr/bin/env node` script, another interpreter's name otherwise).
    if !body.to_ascii_lowercase().contains("\"_prog=node\"") {
        return None;
    }
    let beside = join_windows_path(dir, "node.exe");
    let node = if (files.is_file)(Path::new(&beside)) {
        beside
    } else {
        absolute_folders(path)
            .into_iter()
            .map(|folder| join_windows_path(&folder, "node.exe"))
            .find(|candidate| (files.is_file)(Path::new(candidate)))?
    };
    Some(ShimLaunch::Node {
        node: PathBuf::from(node),
        script: PathBuf::from(script),
    })
}

/// The file npm's cmd-shim starts, relative to the shim's folder with `\` separators, and whether
/// it is started through `"%_prog%"` (an interpreter). Read from the shim's last command line, which
/// cmd-shim writes as `... "%dp0%\<target>" %*` or `... "%_prog%"  "%dp0%\<target>" %*`. None for
/// anything else, so a same-named script that only mentions a package is not taken for npm's.
fn cmd_shim_target(body: &str) -> Option<(String, bool)> {
    let line = body.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("rem") || lower.starts_with("@rem") || lower.starts_with("::") {
        return None;
    }
    let quoted = line.strip_suffix("%*")?.trim_end().strip_suffix('"')?;
    let open = quoted.rfind('"')?;
    let target = &quoted[open + 1..];
    let target_lower = target.to_ascii_lowercase();
    let prefix = ["%dp0%\\", "%~dp0\\"]
        .into_iter()
        .find(|prefix| target_lower.starts_with(prefix))?;
    let rest = &target[prefix.len()..];
    if rest.is_empty() || rest.contains("..") || rest.contains('%') || rest.contains(':') {
        return None;
    }
    let runs_prog = quoted[..open]
        .trim_end()
        .to_ascii_lowercase()
        .ends_with("\"%_prog%\"");
    Some((rest.replace('/', "\\"), runs_prog))
}

/// [resolve] against this host's files, with the child's PATH and PATHEXT.
pub fn resolve_on_host(
    program: &Path,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> Option<ShimLaunch> {
    resolve(
        program.to_str()?,
        path.and_then(OsStr::to_str),
        pathext.and_then(OsStr::to_str),
        &crate::windows_installs::host_std_folders(),
        &Files {
            read: &read_head,
            is_file: &|p: &Path| p.is_file(),
        },
    )
}

/// The first 64 KiB of a file, lossily decoded (a shim is a few hundred bytes).
pub fn read_head(path: &Path) -> Option<String> {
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
    use std::collections::BTreeMap;

    use super::*;

    const NPM: &str = r"C:\Users\dev\AppData\Roaming\npm";
    const PATHEXT: &str = ".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC";
    /// What cmd-shim 6 (npm 10) writes for `@acme/agent-cli` (`#!/usr/bin/env node`).
    const NODE_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@acme\\agent-cli\\dist\\index.js\" %*\r\n";
    /// What cmd-shim writes for a native binary (`@anthropic-ai/claude-code` 2.1).
    const EXE_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe\"   %*\r\n";

    fn run(files: &BTreeMap<String, String>, program: &str, path: &str) -> Option<ShimLaunch> {
        resolve(
            program,
            Some(path),
            Some(PATHEXT),
            &[],
            &Files {
                read: &|p: &Path| files.get(p.to_str().unwrap()).cloned(),
                is_file: &|p: &Path| files.contains_key(p.to_str().unwrap()),
            },
        )
    }

    fn acme_install() -> BTreeMap<String, String> {
        [
            (join_windows_path(NPM, "acme"), "#!/bin/sh\n".to_owned()),
            (join_windows_path(NPM, "acme.cmd"), NODE_SHIM.to_owned()),
            (join_windows_path(NPM, "acme.ps1"), String::new()),
            (
                join_windows_path(NPM, r"node_modules\@acme\agent-cli\dist\index.js"),
                String::new(),
            ),
            (
                r"C:\Program Files\nodejs\node.exe".to_owned(),
                String::new(),
            ),
        ]
        .into_iter()
        .collect()
    }

    fn node_launch(node: &str) -> Option<ShimLaunch> {
        Some(ShimLaunch::Node {
            node: PathBuf::from(node),
            script: PathBuf::from(join_windows_path(
                NPM,
                r"node_modules\@acme\agent-cli\dist\index.js",
            )),
        })
    }

    const PATH: &str =
        r"C:\Windows\system32;C:\Program Files\nodejs\;C:\Users\dev\AppData\Roaming\npm";

    /// A bare npm CLI runs as Node plus its entry script, with Node found on PATH (no shell).
    #[test]
    fn a_bare_npm_node_cli_runs_through_node() {
        let files = acme_install();
        assert_eq!(
            run(&files, "acme", PATH),
            node_launch(r"C:\Program Files\nodejs\node.exe")
        );
        // cmd-shim prefers a node.exe beside the shim.
        let mut beside = files.clone();
        beside.insert(join_windows_path(NPM, "node.exe"), String::new());
        assert_eq!(
            run(&beside, "acme", PATH),
            node_launch(&join_windows_path(NPM, "node.exe"))
        );
        // No Node anywhere: left to std.
        let mut no_node = files;
        no_node.remove(r"C:\Program Files\nodejs\node.exe");
        assert_eq!(run(&no_node, "acme", PATH), None);
    }

    /// The configured full path of the `.cmd`, the `.ps1` or the extensionless sh shim all read the
    /// same `.cmd`.
    #[test]
    fn a_full_shim_path_is_followed() {
        let files = acme_install();
        let expected = node_launch(r"C:\Program Files\nodejs\node.exe");
        for program in ["acme.cmd", "acme.ps1", "acme", "ACME.CMD"] {
            let program = join_windows_path(NPM, program);
            let lookup = |p: &Path| {
                let key = p.to_str().unwrap();
                files
                    .keys()
                    .find(|k| k.eq_ignore_ascii_case(key))
                    .and_then(|k| files.get(k).cloned())
            };
            let found = resolve(
                &program,
                Some(PATH),
                Some(PATHEXT),
                &[],
                &Files {
                    read: &lookup,
                    is_file: &|p: &Path| lookup(p).is_some(),
                },
            );
            assert_eq!(found, expected, "{program}");
        }
        // A path std would start with `.exe` appended is std's (Terra r2), whatever it ends in.
        for (program, exe) in [
            ("acme", "acme.exe"),
            ("acme.cmd", "acme.cmd.exe"),
            ("acme.ps1", "acme.ps1.exe"),
        ] {
            let mut native = files.clone();
            native.insert(join_windows_path(NPM, exe), String::new());
            assert_eq!(
                run(&native, &join_windows_path(NPM, program), PATH),
                None,
                "{program}"
            );
        }
    }

    #[test]
    fn a_shim_naming_a_native_binary_runs_it() {
        let files: BTreeMap<String, String> = [
            (join_windows_path(NPM, "claude.cmd"), EXE_SHIM.to_owned()),
            (
                join_windows_path(
                    NPM,
                    r"node_modules\@anthropic-ai\claude-code\bin\claude.exe",
                ),
                String::new(),
            ),
        ]
        .into();
        assert_eq!(
            run(&files, "claude", PATH),
            Some(ShimLaunch::Program(PathBuf::from(join_windows_path(
                NPM,
                r"node_modules\@anthropic-ai\claude-code\bin\claude.exe"
            ))))
        );
    }

    /// Terra r1: a bare name std would start as a native `.exe` stays std's wherever that `.exe` is,
    /// even after an npm shim in an earlier PATH folder, so a `.cmd` dropped into an earlier folder
    /// cannot take over the launch.
    #[test]
    fn an_exe_std_would_start_is_left_to_std() {
        let later = format!("{PATH};C:\\tools");
        for exe in [
            r"C:\Windows\system32\acme.exe",
            r"C:\tools\acme.exe",
            r"relative\acme.exe",
        ] {
            let mut files = acme_install();
            files.insert(exe.to_owned(), String::new());
            let path = format!("{later};relative");
            assert_eq!(run(&files, "acme", &path), None, "{exe}");
        }
        // Only in std's own folders (the host's program folder, system folders, host PATH).
        let files = acme_install();
        let mut with_exe = files.clone();
        with_exe.insert(r"C:\goat\acme.exe".to_owned(), String::new());
        let found = resolve(
            "acme",
            Some(PATH),
            Some(PATHEXT),
            &[r"C:\goat".to_owned()],
            &Files {
                read: &|p: &Path| with_exe.get(p.to_str().unwrap()).cloned(),
                is_file: &|p: &Path| with_exe.contains_key(p.to_str().unwrap()),
            },
        );
        assert_eq!(found, None);
        // A bare name with its own extension is std's.
        assert_eq!(run(&files, "acme.cmd", PATH), None);
    }

    /// Anything GOAT cannot follow is left to std: an unknown batch file, a shim whose target is
    /// missing or escapes its folder, another interpreter, a relative program or PATH folder.
    #[test]
    fn what_is_not_an_npm_shim_is_left_to_std() {
        let mut files = acme_install();
        files.insert(
            join_windows_path(NPM, "acme.cmd"),
            "@echo off\r\nnode %~dp0\\x.js %*\r\n".to_owned(),
        );
        assert_eq!(run(&files, "acme", PATH), None);

        let mut missing = acme_install();
        missing.remove(&join_windows_path(
            NPM,
            r"node_modules\@acme\agent-cli\dist\index.js",
        ));
        assert_eq!(run(&missing, "acme", PATH), None);

        let mut escaping = acme_install();
        escaping.insert(
            join_windows_path(NPM, "acme.cmd"),
            NODE_SHIM.replace(r"node_modules\@acme", r"..\..\evil"),
        );
        assert_eq!(run(&escaping, "acme", PATH), None);

        let mut sh = acme_install();
        sh.insert(
            join_windows_path(NPM, "acme.cmd"),
            NODE_SHIM.replace("\"_prog=node\"", "\"_prog=sh\""),
        );
        assert_eq!(run(&sh, "acme", PATH), None);

        let files = acme_install();
        assert_eq!(run(&files, r"bin\acme", PATH), None);
        assert_eq!(run(&files, "C:acme", PATH), None);
        assert_eq!(run(&files, "acme", r".;npm;relative\npm"), None);
        assert_eq!(run(&files, "acme.ps1", PATH), None);
    }

    #[test]
    fn launch_parts_put_the_script_first() {
        let (program, lead) = node_launch(r"C:\node\node.exe").unwrap().into_parts();
        assert_eq!(program, PathBuf::from(r"C:\node\node.exe"));
        assert_eq!(
            lead,
            [OsString::from(join_windows_path(
                NPM,
                r"node_modules\@acme\agent-cli\dist\index.js"
            ))]
        );
    }

    /// A PATHEXT listing .PS1 before .CMD makes a bare name find npm's `.ps1` first. Windows starts a
    /// `.ps1` only through PowerShell, so it is followed through the npm `.cmd` beside it, as its full
    /// path is; a `.ps1` without npm's `.cmd` beside it is left to std.
    #[test]
    fn a_ps1_first_pathext_follows_the_cmd_npm_wrote_beside_it() {
        let resolve_with = |files: &BTreeMap<String, String>, pathext: &str| {
            resolve(
                "acme",
                Some(PATH),
                Some(pathext),
                &[],
                &Files {
                    read: &|p: &Path| files.get(p.to_str().unwrap()).cloned(),
                    is_file: &|p: &Path| files.contains_key(p.to_str().unwrap()),
                },
            )
        };
        let ps1_first = ".PS1;.COM;.EXE;.BAT;.CMD";
        let files = acme_install();
        assert_eq!(
            resolve_with(&files, ps1_first),
            node_launch(r"C:\Program Files\nodejs\node.exe")
        );
        let mut lone = files.clone();
        lone.remove(&join_windows_path(NPM, "acme.cmd"));
        assert_eq!(resolve_with(&lone, ps1_first), None);
        // Only an upper-case `.CMD` beside it (a case-sensitive folder): that one is read.
        let mut upper = lone.clone();
        upper.insert(join_windows_path(NPM, "acme.CMD"), NODE_SHIM.to_owned());
        assert_eq!(
            resolve_with(&upper, ps1_first),
            node_launch(r"C:\Program Files\nodejs\node.exe")
        );
        // Its full path reads the same `.CMD`.
        assert_eq!(
            run(&upper, &join_windows_path(NPM, "acme.ps1"), PATH),
            node_launch(r"C:\Program Files\nodejs\node.exe")
        );
        let mut other = files;
        other.insert(
            join_windows_path(NPM, "acme.cmd"),
            "@echo off\r\nnode %~dp0\\x.js %*\r\n".to_owned(),
        );
        assert_eq!(resolve_with(&other, ps1_first), None);
    }

    #[test]
    fn cli_path_skips_posix_and_dead_cmd_before_working_npm_pair() {
        let mut files = acme_install();
        files.insert(r"C:\bad\acme".into(), "#!/bin/sh".into());
        files.insert(r"C:\bad\acme.cmd".into(), NODE_SHIM.into());
        let path = format!(r"C:\bad;{PATH}");
        assert_eq!(
            run(&files, "acme", &path),
            node_launch(r"C:\Program Files\nodejs\node.exe")
        );
    }

    #[test]
    fn cli_path_windows_candidates_pin_the_shim_and_respect_child_pathext() {
        let mut map = acme_install();
        map.insert(r"C:\first\acme".into(), "#!/bin/sh".into());
        map.insert(r"C:\first\acme.cmd".into(), "unknown".into());
        map.insert(r"C:\last\acme.exe".into(), "MZ".into());
        let path = format!(r"C:\first;{PATH};C:\last");
        let files = Files {
            read: &|p| map.get(p.to_str().unwrap()).cloned(),
            is_file: &|p| map.contains_key(p.to_str().unwrap()),
        };
        let candidates = |name: &str, ext: &str| {
            windows_candidates(Path::new(name), Some(&path), Some(ext), vec![], &files)
        };
        let native = PathBuf::from(r"C:\last\acme.exe");
        let shim = PathBuf::from(join_windows_path(NPM, "acme.cmd"));
        assert_eq!(candidates("acme", ".EXE"), std::slice::from_ref(&native));
        assert_eq!(candidates("acme", ".PS1;.CMD"), [native, shim]);
        assert!(candidates(r"C:\first\acme", PATHEXT).is_empty());
    }
}
