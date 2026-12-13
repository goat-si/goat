//! Windows PowerShell 5.1 cannot use a process working directory whose path contains wildcard
//! brackets: startup can leave `Get-Location` in the PowerShell installation folder, and even after
//! `Set-Location` its own relative provider paths do not resolve (#5627). Claude Code inherits that
//! failure in the PowerShell tool. When PowerShell 7 (`pwsh.exe`, which fixed this) is not already on
//! the child's PATH, the Claude process instead runs through a private directory junction whose own
//! name has no wildcard characters. The junction names the same project folder, so file access and git
//! discovery follow it without putting the untrusted project path into shell source.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

use goat2_engine_api::path_env::{split_windows, windows_absolute};

use crate::launch::LaunchOptions;

/// Whether Windows PowerShell 5.1 mishandles `cwd` as a process working directory. `*` and `?` are
/// wildcard characters too, but NTFS file names cannot contain them; brackets are the reachable ones.
pub(crate) fn powershell5_breaks_cwd(cwd: &str) -> bool {
    cwd.contains(['[', ']'])
}

fn child_path(launch: &LaunchOptions) -> Option<OsString> {
    launch
        .env
        .iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| OsString::from(value))
        .or_else(|| {
            std::env::vars_os()
                .find(|(name, _)| name.to_string_lossy().eq_ignore_ascii_case("PATH"))
                .map(|(_, value)| value)
        })
}

/// Whether `pwsh.exe` is visible on a Windows PATH value. Pure string/path logic apart from the
/// injected file check, so it is tested on every OS.
pub(crate) fn pwsh_on_windows_path(path: Option<&OsStr>, is_file: &dyn Fn(&Path) -> bool) -> bool {
    let Some(raw) = path.and_then(OsStr::to_str) else {
        return false;
    };
    split_windows(raw)
        .iter()
        .filter(|entry| windows_absolute(entry))
        .any(|entry| {
            let separator = if entry.ends_with(['\\', '/']) {
                ""
            } else {
                "\\"
            };
            is_file(&PathBuf::from(format!("{entry}{separator}pwsh.exe")))
        })
}

fn needs_link(cwd: &str, path: Option<&OsStr>, is_file: &dyn Fn(&Path) -> bool) -> bool {
    powershell5_breaks_cwd(cwd) && !pwsh_on_windows_path(path, is_file)
}

/// Create or reuse the stable junction this launch needs, returning the working directory to use.
/// The alias is persistent: one reparse point per bracketed project, so Claude's own per-project
/// trust and session state see the same project path across restarts. Failure falls back to the
/// original cwd (the pre-fix behaviour) rather than making an otherwise startable session
/// unavailable.
pub(crate) fn prepare(root: Option<&Path>, launch: &LaunchOptions, cwd: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let path = child_path(launch);
    if !needs_link(cwd, path.as_deref(), &|path| path.is_file()) {
        return None;
    }
    let root = root?;
    if powershell5_breaks_cwd(&root.to_string_lossy()) {
        return None;
    }
    match create(root, Path::new(cwd)) {
        Ok(link) => Some(link),
        Err(error) => {
            tracing::warn!(
                target: "goat2_engine_claude::windows_cwd",
                error = %error,
                "could not create Claude working-directory junction"
            );
            None
        }
    }
}

/// Move only the child process working directory to the prepared junction. The launch request keeps
/// the project path for project-relative files and `--add-dir`, because PowerShell resolves `..`
/// through the junction's parent rather than the project parent.
pub(crate) fn use_process_cwd(launch: &mut crate::process::Launch, prepared: Option<&Path>) {
    if let Some(cwd) = prepared {
        launch.cwd = Some(cwd.to_path_buf());
    }
}

fn link_name(target: &Path) -> String {
    // FNV-1a over the normalized UTF-8 path: stable across Rust versions and process restarts,
    // without adding a hashing dependency for this Windows-only compatibility path.
    let normalized = target.to_string_lossy().replace('/', "\\");
    let normalized = normalized.trim_end_matches('\\');
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("cwd-{hash:016x}")
}

#[cfg(all(test, windows))]
fn same_target(link: &Path, target: &Path) -> bool {
    let Ok(through_link) = std::fs::canonicalize(link) else {
        return false;
    };
    let Ok(direct) = std::fs::canonicalize(target) else {
        return false;
    };
    through_link == direct
}

fn plain_target(target: &Path) -> PathBuf {
    let mut plain = target.to_string_lossy().replace('/', "\\");
    while plain.len() > 3 && plain.ends_with('\\') {
        plain.pop();
    }
    PathBuf::from(plain)
}

fn create(root: &Path, target: &Path) -> io::Result<PathBuf> {
    if !cfg!(windows) {
        return Err(io::Error::other(
            "directory junctions exist on Windows only",
        ));
    }
    let target = plain_target(target);
    if !target.is_absolute() {
        return Err(io::Error::other("junction target must be absolute"));
    }
    if !std::fs::metadata(&target).is_ok_and(|meta| meta.is_dir()) {
        return Err(io::Error::other("junction target must be a directory"));
    }
    goat2_engine_api::private_fs::create_private_dir_all(root)?;
    let link = root.join(link_name(&target));
    if let Some(actual) = goat2_engine_api::windows_junction::read(&link)? {
        return if actual == target {
            Ok(link)
        } else {
            Err(io::Error::other(
                "Claude working-directory junction name collision",
            ))
        };
    }
    match goat2_engine_api::windows_junction::point(&link, &target) {
        Ok(()) => Ok(link),
        Err(error) => {
            // Two sessions of one project can race here: the loser's rename refuses the winner's new
            // link, but the published link is already exactly what this launch needs.
            let winner = goat2_engine_api::windows_junction::read(&link);
            if matches!(winner, Ok(Some(actual)) if actual == target) {
                Ok(link)
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn files(entries: &[&str]) -> BTreeSet<String> {
        entries.iter().map(|entry| entry.to_string()).collect()
    }

    fn has(files: &BTreeSet<String>) -> impl Fn(&Path) -> bool + '_ {
        move |path| files.contains(path.to_str().unwrap())
    }

    #[test]
    fn every_bracket_shape_needs_the_workaround_and_plain_paths_do_not() {
        for cwd in [
            r"C:\work\open[",
            r"C:\work\close]",
            r"C:\work\both[x]",
            r"C:\work\foo[ab]bar",
        ] {
            assert!(powershell5_breaks_cwd(cwd), "{cwd}");
        }
        assert!(!powershell5_breaks_cwd(r"C:\work\plain 한글"));
    }

    #[test]
    fn powershell7_on_the_child_path_avoids_the_workaround() {
        let files = files(&[r"C:\Program Files\PowerShell\7\pwsh.exe"]);
        let path = r"C:\tools;C:\Program Files\PowerShell\7;C:\Windows";
        assert!(pwsh_on_windows_path(Some(OsStr::new(path)), &has(&files)));
        assert!(!needs_link(
            r"C:\work\project [x]",
            Some(OsStr::new(path)),
            &has(&files)
        ));
        assert!(needs_link(
            r"C:\work\project [x]",
            Some(OsStr::new(r"C:\tools;C:\Windows")),
            &has(&files)
        ));
    }

    #[test]
    fn junction_names_are_stable_and_bracket_free() {
        let target = Path::new(r"C:\work\project [x]");
        let name = link_name(target);
        assert_eq!(name, link_name(target));
        assert!(!name.contains(['[', ']']));
        assert_ne!(name, link_name(Path::new(r"C:\work\project [y]")));
    }

    #[test]
    fn quoted_or_relative_path_entries_do_not_hide_the_workaround() {
        let files = files(&[r"C:\tools with space\pwsh.exe"]);
        let quoted = r#""C:\tools with space";C:\Windows"#;
        assert!(pwsh_on_windows_path(Some(OsStr::new(quoted)), &has(&files)));
        let relative = r"tools;C:\Windows";
        assert!(needs_link(
            r"C:\work\project [x]",
            Some(OsStr::new(relative)),
            &has(&files)
        ));
    }

    #[test]
    fn project_relative_launch_files_keep_the_project_base_when_process_cwd_is_aliased() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join("parent");
        let project = parent.join("project [x]");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(parent.join("settings.json"), br#"{"env":{"X_TEST":"1"}}"#).unwrap();
        let options = LaunchOptions {
            launch_args: vec!["--settings".to_owned(), "../settings.json".to_owned()],
            ..Default::default()
        };
        let model = crate::launch::CompiledModel::compile(&goat2_contracts::ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("claudeAgent"),
            model: "claude-sonnet-4-5".into(),
            options: None,
        });
        let identity = crate::launch::SessionIdentity::New("sess-cwd".into());
        let request = crate::launch::LaunchRequest {
            cwd: project.to_str().unwrap(),
            model: &model,
            permission_mode: crate::launch::PermissionMode::Default,
            identity: &identity,
            mcp_url: None,
            subagents: crate::launch::SubagentPolicy::Default,
        };
        let (mut launch, _, _) = crate::launch::build_launch(&options, &request)
            .expect("parent-relative settings resolve from the project cwd");
        assert_eq!(launch.cwd.as_deref(), Some(project.as_path()));
        let alias = temp.path().join("links").join("cwd-test");
        use_process_cwd(&mut launch, Some(&alias));
        assert_eq!(launch.cwd.as_deref(), Some(alias.as_path()));
        assert!(
            launch
                .args
                .windows(2)
                .any(|pair| pair[0] == "--add-dir" && pair[1] == project.as_os_str()),
            "--add-dir must keep the project path: {:?}",
            launch.args
        );
    }

    #[cfg(windows)]
    #[test]
    fn prepare_makes_and_reuses_a_private_bracket_free_junction() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("project 한글 [x]");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("sum.test.cjs"), b"test").unwrap();
        let root = temp.path().join("links");
        let mut launch = LaunchOptions::default();
        launch
            .env
            .push(("PATH".to_owned(), r"C:\Windows".to_owned()));
        assert_eq!(prepare(Some(&root), &launch, r"C:\work\plain 한글"), None);

        let link = prepare(Some(&root), &launch, target.to_str().unwrap()).unwrap();
        assert!(!link.to_string_lossy().contains(['[', ']']));
        assert_eq!(std::fs::read(link.join("sum.test.cjs")).unwrap(), b"test");
        assert!(same_target(&link, &target));
        assert!(goat2_engine_api::private_fs::is_private(&root).unwrap());
        assert_eq!(
            prepare(Some(&root), &launch, target.to_str().unwrap()),
            Some(link.clone())
        );

        let mut powershell = std::process::Command::new("powershell.exe");
        powershell
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "(Get-Location).Path; Test-Path -LiteralPath './sum.test.cjs'; Test-Path env:GOAT2_DATA_DIR",
            ])
            .current_dir(&link);
        goat2_engine_api::process::scrub_host_runtime_env(&mut powershell);
        let output = powershell.output().unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        let location = stdout.lines().next().unwrap_or_default().trim_end();
        let junction_name = link.file_name().unwrap().to_string_lossy();
        assert!(
            location.ends_with(junction_name.as_ref()) && !location.contains(['[', ']']),
            "PowerShell did not start at the bracket-free junction: {stdout}"
        );
        assert!(
            stdout.lines().any(|line| line.trim() == "True"),
            "relative test file missing from output"
        );
        assert!(
            stdout.lines().any(|line| line.trim() == "False"),
            "host runtime data-dir variable reached the PowerShell child: {stdout}"
        );
    }
}
