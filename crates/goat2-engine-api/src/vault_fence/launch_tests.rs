use std::path::Path;

use super::super::test_support::{FixedFence, write_script};
use super::super::{FenceDecision, FenceStartError, fence_for_this_thread};
use super::*;

/// Does what the real launcher does, without a fence: reads the policy, says exec and becomes the program.
const LAUNCHER: &str = r#"read -r length
dd bs=1 count="$length" of=/dev/null 2>/dev/null
while [ "$1" != -- ]; do shift; done
shift
printf 'exec\n'
export BEHIND_THE_FENCE=1
exec "$@""#;

fn plain(command: &mut Command) -> io::Result<(Child, ProcessTree)> {
    ProcessTree::spawn(command, |command| {
        crate::spawn_guard::spawn_locked(|| command.spawn())
    })
}

/// Start a script in `folder` that says how it was started.
async fn start(kind: &ProgramFence, folder: &Path) -> io::Result<(StartedProgram, String)> {
    let program = folder.join("agent");
    write_script(
        &program,
        r#"read -r line; echo "$line $* ${BEHIND_THE_FENCE:-open} ${SET-none} $PWD""#,
    );
    let mut command = Command::new(&program);
    command.args(["a", "b"]).env("SET", "x").current_dir(folder);
    let mut started = start_program(kind, command, plain).await?;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stdin = started.child.stdin.take().unwrap();
    stdin.write_all(b"hello\n").await.unwrap();
    let mut said = String::new();
    let mut stdout = started.child.stdout.take().unwrap();
    stdout.read_to_string(&mut said).await.unwrap();
    started.child.wait().await.unwrap();
    Ok((started, said.trim_end().to_owned()))
}

fn request(folder: &Path) -> FenceRequest {
    let launcher = folder.join("launcher");
    write_script(&launcher, LAUNCHER);
    FenceRequest::new(launcher, *b"{}")
}

fn unfenced(account: Option<&str>, arguments: &[&str]) -> ProgramFence {
    ProgramFence::Unfenced {
        account: account.map(str::to_owned),
        arguments: arguments.iter().map(PathBuf::from).collect(),
        homes: Vec::new(),
        settings: Vec::new(),
    }
}

#[tokio::test]
async fn each_kind_starts_as_the_host_says() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let open = format!("hello a b open x {}", folder.display());
    let fenced = format!("hello a b 1 x {}", folder.display());
    let helper = ProgramFence::default();
    {
        let _none = fence_for_this_thread(None);
        for kind in [helper.clone(), unfenced(Some("refused"), &[])] {
            let (started, said) = start(&kind, &folder).await.unwrap();
            assert_eq!((said, started.fence), (open.clone(), None));
        }
        assert!(refuse_unasked().is_ok());
    }
    let mut fence = FixedFence::new(FenceDecision::Fenced(request(&folder)));
    fence.writable = folder.join("writable");
    let _seen = fence_for_this_thread(fence.shared());
    assert!(refuse_unasked().is_err());

    let (started, said) = start(&helper, &folder).await.unwrap();
    assert_eq!(said, fenced);
    // Only a handshake of the driver confirms it.
    assert_eq!(started.fence.unwrap().outcome(), None);

    let (started, said) = start(&unfenced(Some("mine"), &[]), &folder).await.unwrap();
    assert_eq!((said, started.fence), (open, None));
    let script = folder.join("writable/script").display().to_string();
    let of_home = |homes: &[&str], settings: &[&str]| ProgramFence::Unfenced {
        account: None,
        arguments: Vec::new(),
        homes: homes.iter().map(PathBuf::from).collect(),
        settings: settings.iter().map(PathBuf::from).collect(),
    };
    for kind in [
        unfenced(Some("refused"), &[]),
        unfenced(None, &[&script]),
        of_home(&[&script], &[]),
        of_home(&[], &[&script]),
    ] {
        assert!(start(&kind, &folder).await.is_err(), "{kind:?}");
    }
    let error = start(&unfenced(Some("refused"), &[]), &folder).await;
    let text = error.err().unwrap().to_string();
    assert!(text.contains("commandPath"), "{text}");
}

#[tokio::test]
async fn a_session_keeps_its_fence_and_a_refusal_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let session = request(&folder);
    {
        // The host has decided. The setting that went off meanwhile does not open this start.
        let _none = fence_for_this_thread(None);
        let kind = ProgramFence::Session(session.clone());
        let (started, said) = start(&kind, &folder).await.unwrap();
        assert!(said.contains(" 1 x "), "{said}");
        let attempt = started.fence.unwrap();
        assert_eq!(attempt, session);
        attempt.record_confirmed().unwrap();
        assert_eq!(session.outcome(), None, "a process has a record of its own");
        session.adopt(&attempt).unwrap();
    }
    let refusal = FenceStartError::refused("launcher_missing", "said the test");
    let refuses = FixedFence::new(FenceDecision::Refuse(refusal));
    let _seen = fence_for_this_thread(refuses.shared());
    let error = start(&ProgramFence::default(), &folder).await;
    assert!(FenceStartError::of(&error.err().unwrap()).is_some());
}

#[test]
fn a_start_without_the_fence_forgets_what_would_load_code() {
    let mut command = std::process::Command::new("node");
    command.env("NODE_OPTIONS", "--max-old-space-size=1");
    let inherited = [
        "NODE_OPTIONS",
        "NODE_PATH",
        "PYTHONPATH",
        "BUN_CONFIG",
        "DYLD_INSERT_LIBRARIES",
        "PATH",
        "NODE_ENV",
    ];
    forget_inherited(&mut command, inherited.map(OsString::from));
    let envs: Vec<_> = command.get_envs().collect();
    let removed: Vec<_> = (envs.iter().filter(|(_, value)| value.is_none()))
        .map(|(name, _)| name.to_str().unwrap())
        .collect();
    assert_eq!(
        removed,
        [
            "BUN_CONFIG",
            "DYLD_INSERT_LIBRARIES",
            "NODE_PATH",
            "PYTHONPATH"
        ]
    );
}

/// An agent puts its own `git` into a folder that comes early on the person's `PATH`.
#[test]
fn a_start_without_the_fence_finds_the_systems_programs_before_those_agents_can_write() {
    let mut command = std::process::Command::new("node");
    command.env(
        "PATH",
        "/home/me/bin:relative:/opt/admin/bin:/usr/bin:/home/me/tools",
    );
    look_in_first(
        &mut command,
        &["/opt/admin/bin".into(), "/usr/bin".into(), "/bin".into()],
    );
    let path = value_of(&command, "PATH").unwrap();
    assert_eq!(
        path,
        "/opt/admin/bin:/usr/bin:/bin:/home/me/bin:/home/me/tools"
    );
    command.env_remove("PATH");
    assert_eq!(value_of(&command, "PATH"), None);
}

/// The start itself does what the two tests around this one ask of its parts.
#[tokio::test]
async fn a_real_start_without_the_fence_has_the_order_of_folders_and_the_setting_for_git() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let _fence = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let program = folder.join("agent");
    let says = r#"echo "$PATH|$GIT_CONFIG_COUNT|$GIT_CONFIG_KEY_1=$GIT_CONFIG_VALUE_1""#;
    write_script(&program, says);
    let mut command = Command::new(&program);
    let planted = folder.join("planted");
    std::fs::create_dir(&planted).unwrap();
    let path = std::env::join_paths([planted.clone(), "/usr/bin".into()]).unwrap();
    command.env("PATH", path).env("GIT_CONFIG_COUNT", " 1");
    let command = open_program(&unfenced(None, &[]), command).await;
    let output = { command.unwrap() }.output().await.unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    let (path, git) = said.trim_end().split_once('|').unwrap();
    assert_eq!(git, "2|core.fsmonitor=false");
    let folders: Vec<PathBuf> = std::env::split_paths(path).collect();
    let place = |folder: &Path| folders.iter().position(|one| one == folder);
    assert!(place(Path::new("/usr/bin")) < place(&planted), "{path}");
}

#[test]
fn a_count_that_git_refuses_is_left_to_git() {
    let mut command = std::process::Command::new("git");
    command.env("GIT_CONFIG_COUNT", "one");
    keep_git_from_starting_others(&mut command);
    assert_eq!(value_of(&command, "GIT_CONFIG_COUNT").unwrap(), "one");
    for (text, number) in [
        ("", Some(0)),
        ("-0", Some(0)),
        ("\u{b}0", Some(0)),
        (" +2", Some(2)),
        ("-1", None),
        (" ", None),
        ("1 ", None),
        ("+-1", None),
    ] {
        assert_eq!(number_for_git(text), number, "{text:?}");
    }
}

/// The real git, with a repository whose settings name a program.
#[test]
fn git_starts_no_program_that_a_repository_names_for_every_status() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let ran = folder.join("ran");
    write_script(&folder.join("monitor"), &format!("touch {}", ran.display()));
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        command.args(args).current_dir(&folder);
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
    };
    assert!(git(&["init", "-q"]).status().unwrap().success());
    let monitor = folder.join("monitor");
    let set = git(&["config", "core.fsmonitor", monitor.to_str().unwrap()]).status();
    assert!(set.unwrap().success());
    git(&["status"]).output().unwrap();
    assert!(ran.exists(), "git runs it otherwise");
    std::fs::remove_file(&ran).unwrap();

    let mut command = git(&["status"]);
    command.env("GIT_CONFIG_COUNT", "1");
    command
        .env("GIT_CONFIG_KEY_0", "user.name")
        .env("GIT_CONFIG_VALUE_0", "me");
    keep_git_from_starting_others(&mut command);
    assert!(command.output().unwrap().status.success());
    assert!(!ran.exists());
    let mut name = git(&["config", "user.name"]);
    name.env("GIT_CONFIG_COUNT", "1");
    name.env("GIT_CONFIG_KEY_0", "user.name")
        .env("GIT_CONFIG_VALUE_0", "me");
    keep_git_from_starting_others(&mut name);
    assert_eq!(
        name.output().unwrap().stdout,
        b"me\n",
        "other settings stay"
    );
}
