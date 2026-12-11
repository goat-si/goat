//! No Node inspector in a child the host starts (owner 2026-11-30). Electron's
//! EnableNodeCliInspectArguments fuse does not cover run-as-node mode (a Node helper run on the app's
//! Electron binary), and a host
//! may have been started by an older app or by hand with an inspector in NODE_OPTIONS; a child that
//! inherits it opens (and with -brk/-wait pauses on) a debugger before any guard of its own runs.
//! Every engine driver's spawn and the host's own child spawns call [strip_inspector_args] and
//! [remove_inspector_node_options] (the TUI launcher their _decided forms), so this
//! holds whoever started the host. Only a debugging build (GOAT2_DEV_INSPECT=1 in the host's
//! environment, set by the Dev app for such a build alone) keeps them.

use std::ffi::{OsStr, OsString};
use std::sync::atomic::{AtomicBool, Ordering};

const DEV_INSPECT: &str = "GOAT2_DEV_INSPECT";
/// The variable [remove_inspector_node_options] removes.
pub const NODE_OPTIONS: &str = "NODE_OPTIONS";

/// Whether the host was deliberately started to allow an inspector (debugging build).
pub fn inspector_allowed() -> bool {
    std::env::var_os(DEV_INSPECT).is_some_and(|v| v == "1")
}

/// Whether a NODE_OPTIONS value could ask Node for an inspector. Fails closed: Node unquotes and
/// unescapes the value and accepts underscores for dashes, so every quote and backslash is deleted
/// first and any mention counts.
pub fn node_options_mention_inspector(value: &OsStr) -> bool {
    let text: String = value
        .to_string_lossy()
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect::<String>()
        .to_ascii_lowercase();
    text.contains("inspect") || text.contains("debug-port") || text.contains("debug_port")
}

/// Node's inspector flags (argv form). Bare --debug is left alone: CLIs such as Claude Code use it.
fn inspector_flag(arg: &str) -> Option<bool> {
    let name = arg.split('=').next().unwrap_or(arg).replace('_', "-");
    let takes_value = matches!(
        name.as_str(),
        "--inspect-port" | "--inspect-publish-uid" | "--debug-port"
    );
    let is_flag = takes_value
        || matches!(
            name.as_str(),
            "--inspect" | "--inspect-brk" | "--inspect-wait" | "--debug-brk"
        );
    is_flag.then_some(takes_value && !arg.contains('='))
}

/// Whether the child is the Node runtime itself, judged by the executable that will actually run:
/// the program as given, the file it resolves to (a symlink such as `my-node` -> node counts; a bare
/// name is looked up on the child's PATH), or ELECTRON_RUN_AS_NODE=1 in the child's environment (set
/// for it, or inherited when `inherits`), as a helper on the app's binary runs. Relative paths resolve against the
/// child's working directory `cwd` (None: this process's own). Only then are argv options
/// Node's own; any other program's argv belongs to the program (Codex, Claude, Pi, ACP agents) and
/// Node reads only NODE_OPTIONS there, which is removed separately. Residual: a renamed copy of the
/// Node binary cannot be told apart without running it; it still gets no inspector NODE_OPTIONS.
pub fn runs_as_node(
    program: &OsStr,
    env_set: &[(OsString, OsString)],
    inherits: bool,
    cwd: Option<&std::path::Path>,
) -> bool {
    let effective = |wanted: &str| -> Option<OsString> {
        match env_set
            .iter()
            .rev()
            .find(|(name, _)| same_name(name, wanted))
        {
            Some((_, value)) => Some(value.clone()),
            None if inherits => std::env::var_os(wanted),
            None => None,
        }
    };
    if effective("ELECTRON_RUN_AS_NODE").is_some_and(|value| value == "1") {
        return true;
    }
    let path = std::path::Path::new(program);
    // The child execs after its chdir: a relative path, or a relative PATH entry, means the child's
    // directory.
    let in_child_dir = |p: &std::path::Path| match cwd {
        Some(dir) if p.is_relative() => dir.join(p),
        _ => p.to_path_buf(),
    };
    let located = if path.components().count() > 1 {
        Some(in_child_dir(path))
    } else {
        effective("PATH").and_then(|dirs| {
            crate::path_env::split_paths(&dirs)
                .map(|dir| in_child_dir(&dir))
                .flat_map(|dir| {
                    let plain = dir.join(path);
                    // Windows finds a bare name with its .exe.
                    let exe = cfg!(windows).then(|| dir.join(path).with_extension("exe"));
                    std::iter::once(plain).chain(exe)
                })
                .find(|candidate| executable(candidate))
        })
    };
    let resolved = located
        .as_deref()
        .and_then(|p| std::fs::canonicalize(p).ok());
    [Some(path), located.as_deref(), resolved.as_deref()]
        .into_iter()
        .flatten()
        .any(is_node_name)
}

/// What exec's PATH search accepts: a regular file this process may execute, by X_OK with
/// its effective ids as exec decides (a file on Windows). An earlier match this user cannot run is
/// skipped even when another user's execute bit is set, so the one that would really run is found.
/// Same check as [crate::path_env::resolve_program].
fn executable(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        crate::path_env::runnable(path) == Some(true)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn is_node_name(path: &std::path::Path) -> bool {
    let base = path
        .file_name()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    matches!(base.as_deref(), Some("node" | "node.exe" | "nodejs"))
}

/// [strip_inspector_args_decided] with this host's own decision ([inspector_allowed]).
pub fn strip_inspector_args(
    program: &OsStr,
    args: &[OsString],
    env_set: &[(OsString, OsString)],
    inherits: bool,
    cwd: Option<&std::path::Path>,
) -> (Vec<OsString>, bool) {
    strip_inspector_args_decided(program, args, env_set, inherits, cwd, inspector_allowed())
}

/// For a Node-runtime child ([runs_as_node]), the arguments without any Node inspector flag, and
/// whether anything was removed. Node accepts its options anywhere before the script, among other
/// options and their values, so every inspector flag goes (fail closed); a bare valued flag also
/// drops its value unless the next argument is itself an option. The cost: an argument after the
/// script that reads exactly like an inspector flag goes too, and no Node child the host starts
/// passes one. The word `inspect` goes as well wherever it sits: as Node's first argument it is the
/// debugger client, which starts a second Node with --inspect-brk. Any other program, or `allowed`, keeps its arguments unchanged.
pub fn strip_inspector_args_decided(
    program: &OsStr,
    args: &[OsString],
    env_set: &[(OsString, OsString)],
    inherits: bool,
    cwd: Option<&std::path::Path>,
    allowed: bool,
) -> (Vec<OsString>, bool) {
    if allowed || !runs_as_node(program, env_set, inherits, cwd) {
        return (args.to_vec(), false);
    }
    let mut kept = Vec::with_capacity(args.len());
    let mut removed = false;
    let mut i = 0;
    while i < args.len() {
        // `node inspect ...` is Node's debugger client: it starts a second Node with --inspect-brk.
        if args[i] == "inspect" {
            removed = true;
            i += 1;
            continue;
        }
        match args[i].to_str().and_then(inspector_flag) {
            Some(consumes_next) => {
                removed = true;
                i += 1;
                if consumes_next
                    && args
                        .get(i)
                        .and_then(|a| a.to_str())
                        .is_some_and(|a| !a.starts_with('-'))
                {
                    i += 1;
                }
            }
            None => {
                kept.push(args[i].clone());
                i += 1;
            }
        }
    }
    if removed {
        note_removed();
    }
    (kept, removed)
}

/// Call on the built command, just before it is spawned: reads what the command sets or
/// removes, falls back to the host's own value when the child inherits the host's environment
/// (`inherits` false after `env_clear`), and removes NODE_OPTIONS when it mentions an inspector.
/// Tokio commands pass `command.as_std_mut()`. Returns whether it removed it.
pub fn remove_inspector_node_options(command: &mut std::process::Command, inherits: bool) -> bool {
    remove_inspector_node_options_decided(command, inherits, inspector_allowed())
}

/// [remove_inspector_node_options] with an explicit decision (the TUI launcher gets its host's
/// decision through the relay, never from its own environment).
pub fn remove_inspector_node_options_decided(
    command: &mut std::process::Command,
    inherits: bool,
    allowed: bool,
) -> bool {
    if allowed {
        return false;
    }
    let explicit = command
        .get_envs()
        .find(|(name, _)| is_node_options(name))
        .map(|(_, value)| value.map(OsStr::to_os_string));
    let effective = match explicit {
        Some(set_or_removed) => set_or_removed,
        None if inherits => std::env::var_os(NODE_OPTIONS),
        None => None,
    };
    let remove = effective.is_some_and(|value| node_options_mention_inspector(&value));
    if remove {
        command.env_remove(NODE_OPTIONS);
        note_removed();
    }
    remove
}

/// Whether an environment name is NODE_OPTIONS: case-insensitive on Windows, where environment
/// names are (node_options there is the same variable), exact elsewhere.
pub fn is_node_options(name: &OsStr) -> bool {
    same_name(name, NODE_OPTIONS)
}

fn same_name(name: &OsStr, wanted: &str) -> bool {
    if cfg!(windows) {
        name.to_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
    } else {
        name == wanted
    }
}

static NOTED: AtomicBool = AtomicBool::new(false);

/// One stderr line per host process (the app writes the host's stderr to host.log).
fn note_removed() {
    if !NOTED.swap(true, Ordering::Relaxed) {
        eprintln!("goat2: removed Node inspector options from a child process (no inspector)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn node_options_fail_closed() {
        for v in [
            "--inspect-brk",
            "\"--inspect-brk=127.0.0.1:0\"",
            "\"--in\\\\spect=0\"",
            "--in\"spect\"-wait",
            "--debug_port=1",
            "--INSPECT",
        ] {
            assert!(node_options_mention_inspector(OsStr::new(v)), "{v}");
        }
        assert!(!node_options_mention_inspector(OsStr::new(
            "--require=\"/a  b/hook.js\" --max-old-space-size=4096"
        )));
    }

    #[test]
    fn a_built_command_loses_an_inspector_node_options() {
        if inspector_allowed() {
            return;
        }
        let mut c = std::process::Command::new("true");
        c.env("NODE_OPTIONS", "\"--inspect-brk=0\"");
        assert!(remove_inspector_node_options(&mut c, true));
        assert!(
            c.get_envs()
                .any(|(n, v)| n == "NODE_OPTIONS" && v.is_none())
        );
        let mut c = std::process::Command::new("true");
        c.env("NODE_OPTIONS", "--max-old-space-size=4096");
        assert!(!remove_inspector_node_options(&mut c, true));
        let mut c = std::process::Command::new("true");
        c.env_clear();
        assert!(!remove_inspector_node_options(&mut c, false));
    }

    #[test]
    fn a_child_or_instance_environment_cannot_switch_the_strip_off() {
        // GOAT2_DEV_INSPECT counts only in the host's own environment: a provider instance's launch
        // environment (env_set on the child) setting it must not keep an inspector.
        if inspector_allowed() {
            return;
        }
        let mut c = std::process::Command::new("true");
        c.env("GOAT2_DEV_INSPECT", "1")
            .env("NODE_OPTIONS", "--inspect-brk=0");
        assert!(remove_inspector_node_options(&mut c, true));
        let mut c = std::process::Command::new("true");
        c.env_clear()
            .env("GOAT2_DEV_INSPECT", "1")
            .env("NODE_OPTIONS", "--inspect");
        assert!(remove_inspector_node_options(&mut c, false));
    }

    #[test]
    fn node_options_names_follow_the_platform() {
        assert!(is_node_options(OsStr::new("NODE_OPTIONS")));
        assert_eq!(is_node_options(OsStr::new("node_options")), cfg!(windows));
        assert_eq!(is_node_options(OsStr::new("Node_Options")), cfg!(windows));
        assert!(!is_node_options(OsStr::new("NODE_OPTIONS_X")));
    }

    #[cfg(windows)]
    #[test]
    fn a_mixed_case_node_options_on_windows_is_caught() {
        if inspector_allowed() {
            return;
        }
        let mut c = std::process::Command::new("cmd");
        c.env_clear().env("node_options", "--inspect-brk");
        assert!(remove_inspector_node_options(&mut c, false));
    }

    #[test]
    fn argv_loses_inspector_flags_only_for_a_node_runtime() {
        let node = OsStr::new("/usr/local/bin/node");
        // Node reads options anywhere before the script, among other options and their values.
        let (kept, removed) = strip_inspector_args_decided(
            node,
            &os(&[
                "--no-warnings",
                "--inspect-brk=127.0.0.1:0",
                "--require",
                "hook.js",
                "--inspect-port",
                "9300",
                "--inspect_wait",
                "--inspect-publish-uid",
                "-e",
                "code",
            ]),
            &[],
            false,
            None,
            false,
        );
        assert!(removed);
        assert_eq!(
            kept,
            os(&["--no-warnings", "--require", "hook.js", "-e", "code"])
        );
        // A helper on the app's Electron binary run as Node.
        let electron = OsStr::new("/Applications/GOAT 2 (Dev).app/Contents/MacOS/GOAT 2 (Dev)");
        let env = vec![(OsString::from("ELECTRON_RUN_AS_NODE"), OsString::from("1"))];
        let (kept, _) = strip_inspector_args_decided(
            electron,
            &os(&["--inspect", "main.js"]),
            &env,
            false,
            None,
            false,
        );
        assert_eq!(kept, os(&["main.js"]));
        // Node's debugger client subcommand goes too.
        let (kept, removed) = strip_inspector_args_decided(
            node,
            &os(&["inspect", "-e", "1"]),
            &[],
            false,
            None,
            false,
        );
        assert!(removed);
        assert_eq!(kept, os(&["-e", "1"]));
        // Any other program keeps its arguments: Pi's system prompt that reads like a flag stays.
        let pi = os(&["--append-system-prompt", "--inspect-brk", "--model", "m"]);
        assert_eq!(
            strip_inspector_args_decided(OsStr::new("pi"), &pi, &[], false, None, false),
            (pi.clone(), false)
        );
        let codex = os(&["app-server", "--listen", "stdio://"]);
        assert_eq!(
            strip_inspector_args_decided(OsStr::new("codex"), &codex, &[], false, None, false),
            (codex.clone(), false)
        );
        // An explicit allow keeps everything.
        let brk = os(&["--inspect-brk", "-e", "1"]);
        assert_eq!(
            strip_inspector_args_decided(node, &brk, &[], false, None, true),
            (brk.clone(), false)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_node_reached_through_another_name_is_node() {
        let dir = std::env::temp_dir().join(format!("goat2-node-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("node");
        std::fs::write(&real, b"").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.join("my-node");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // By path, and as a bare name on the child's PATH.
        assert!(runs_as_node(link.as_os_str(), &[], false, None));
        let path = vec![(OsString::from("PATH"), dir.clone().into_os_string())];
        assert!(runs_as_node(OsStr::new("my-node"), &path, false, None));
        assert!(!runs_as_node(OsStr::new("my-node"), &[], false, None));
        let other = dir.join("pi");
        std::fs::write(&other, b"").unwrap();
        assert!(!runs_as_node(other.as_os_str(), &[], false, None));
        // Relative to the child's directory: ./my-node, and a relative PATH entry.
        assert!(runs_as_node(
            OsStr::new("./my-node"),
            &[],
            false,
            Some(&dir)
        ));
        assert!(!runs_as_node(
            OsStr::new("./my-node"),
            &[],
            false,
            Some(std::path::Path::new("/"))
        ));
        let parent = dir.parent().unwrap();
        let rel = vec![(
            OsString::from("PATH"),
            OsString::from(dir.file_name().unwrap()),
        )];
        assert!(runs_as_node(
            OsStr::new("my-node"),
            &rel,
            false,
            Some(parent)
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_decided_env_check_ignores_this_process_environment() {
        let mut c = std::process::Command::new("true");
        c.env("NODE_OPTIONS", "--inspect");
        assert!(!remove_inspector_node_options_decided(&mut c, false, true));
        assert!(remove_inspector_node_options_decided(&mut c, false, false));
    }

    /// G-INSPECT: exec's PATH search skips a file this user may not execute even when another
    /// user's execute bit is set, so the Node symlink in a later entry is what really runs.
    #[cfg(unix)]
    #[test]
    fn an_earlier_entry_this_user_cannot_run_does_not_hide_a_renamed_node() {
        use std::os::unix::fs::PermissionsExt;
        // An X_OK check succeeds for root on any execute bit, so the case cannot be built as root.
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        // Group and others may run it; its owner (this user) may not.
        let blocked = first.join("my-node");
        std::fs::write(&blocked, b"").unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o611)).unwrap();
        let real = second.join("node");
        std::fs::write(&real, b"").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&real, second.join("my-node")).unwrap();
        let path = vec![(
            OsString::from("PATH"),
            std::env::join_paths([&first, &second]).unwrap(),
        )];
        assert!(runs_as_node(OsStr::new("my-node"), &path, false, None));
        let argv = os(&["--inspect=9229", "app.js"]);
        assert_eq!(
            strip_inspector_args_decided(OsStr::new("my-node"), &argv, &path, false, None, false),
            (os(&["app.js"]), true)
        );
        // Only the blocked entry: nothing this user can run is Node.
        let only_first = vec![(OsString::from("PATH"), first.clone().into_os_string())];
        assert!(!runs_as_node(
            OsStr::new("my-node"),
            &only_first,
            false,
            None
        ));
    }
}
