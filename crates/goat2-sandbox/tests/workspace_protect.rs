//! Repository control files stay as they are, run against the real kernel and the real launcher.
//!
//! Every attack runs in the sandbox with its workspace writable. Hosts that block unprivileged user
//! namespaces (Ubuntu's AppArmor default) cannot protect a workspace; there the launcher must refuse,
//! which these tests check instead. [namespaces_work] decides with its own probe, so a launcher that
//! always refuses fails here.
#![cfg(target_os = "linux")]

use std::io::{self, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::LazyLock;

use goat2_sandbox::{
    FilesystemAskAccess, FilesystemAskGrant, FilesystemAskOutcome, FilesystemAskRule,
    SandboxPolicy, evaluate_filesystem_access,
};

const STAGE: &str = "linux_workspace_protect";
/// The launcher refuses a PATH with a folder others can write, which a test machine may have.
const SAFE_PATH: &str = "/usr/bin:/bin";

fn os(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Enter a user namespace where this process is `uid`. Only makes async-signal-safe calls.
fn enter_user_namespace(map: &str) -> io::Result<()> {
    // SAFETY: plain syscalls on constant strings and a borrowed buffer.
    unsafe {
        os(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS))?;
        for (file, text) in [
            (c"/proc/self/setgroups", "deny"),
            (c"/proc/self/uid_map", map),
            (c"/proc/self/gid_map", map),
        ] {
            let fd = libc::open(file.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if fd < 0 || libc::write(fd, text.as_ptr().cast(), text.len()) < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::close(fd);
        }
        os(libc::mount(
            c"none".as_ptr(),
            c"/".as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        ))
    }
}

/// A map with this process's id seen as `inside`. The test user's uid and gid must match.
fn id_map(inside: u32) -> Option<String> {
    // SAFETY: infallible queries.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    (uid == gid).then(|| format!("{inside} {uid} 1"))
}

fn namespaces_work() -> bool {
    static WORK: LazyLock<bool> = LazyLock::new(|| {
        // SAFETY: infallible query.
        let map = format!("0 {} 1", unsafe { libc::geteuid() });
        let mut probe = Command::new("/bin/true");
        // SAFETY: only async-signal-safe calls on memory allocated before the fork.
        unsafe { probe.pre_exec(move || enter_user_namespace(&map)) };
        let works = probe.status().is_ok_and(|status| status.success());
        if !works {
            eprintln!("user namespaces are blocked here: checking the refusal instead");
        }
        works
    });
    *WORK
}

#[derive(Clone, Copy)]
enum Before {
    Nothing,
    /// The kernel refuses this syscall.
    Refuse(libc::c_long),
    /// The launcher runs as uid 0 with every capability of its user namespace.
    Root,
}

fn launch(policy: &SandboxPolicy, before: Before, program: &[&str]) -> Output {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&serde_json::to_vec(policy).unwrap())
        .unwrap();
    file.rewind().unwrap();
    let fd = file.as_raw_fd();
    let root_map = matches!(before, Before::Root).then(|| id_map(0).expect("uid equals gid"));
    let mut filter = match before {
        Before::Refuse(nr) => vec![
            libc::sock_filter {
                code: 0x20,
                jt: 0,
                jf: 0,
                k: 0,
            },
            libc::sock_filter {
                code: 0x15,
                jt: 0,
                jf: 1,
                k: u32::try_from(nr).unwrap(),
            },
            libc::sock_filter {
                code: 0x06,
                jt: 0,
                jf: 0,
                k: 0x0005_0000 | libc::EPERM as u32,
            },
            libc::sock_filter {
                code: 0x06,
                jt: 0,
                jf: 0,
                k: 0x7fff_0000,
            },
        ],
        _ => Vec::new(),
    };
    let (filter_at, filter_len) = (filter.as_mut_ptr() as usize, filter.len() as u16);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-sandbox-exec"));
    cmd.args(["--policy-fd", "3", "--"])
        .args(program)
        .env("PATH", SAFE_PATH);
    // SAFETY: only async-signal-safe calls on memory that outlives the spawn.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 {
                return Err(io::Error::last_os_error());
            }
            if fd == 3 {
                os(libc::fcntl(3, libc::F_SETFD, 0))?;
            }
            if let Some(map) = &root_map {
                enter_user_namespace(map)?;
            }
            if filter_len > 0 {
                let program = libc::sock_fprog {
                    len: filter_len,
                    filter: filter_at as *mut libc::sock_filter,
                };
                os(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
                os(libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    &program as *const libc::sock_fprog,
                ))?;
            }
            Ok(())
        });
    }
    let output = cmd.output().unwrap();
    drop(filter);
    output
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn policy(write_paths: &[&Path]) -> SandboxPolicy {
    let mut policy = SandboxPolicy {
        read_paths: [
            "/bin",
            "/usr/bin",
            "/lib",
            "/lib64",
            "/usr/lib",
            "/usr/lib64",
            "/usr/libexec",
            "/usr/share/git-core",
            "/dev/null",
            "/dev/urandom",
            "/proc/self",
        ]
        .iter()
        .map(PathBuf::from)
        .filter(|path| path.exists())
        .collect(),
        write_paths: write_paths.iter().map(|path| path.to_path_buf()).collect(),
        working_dir: Some(write_paths[0].to_path_buf()),
        allow_fork: true,
        ..Default::default()
    };
    for (key, value) in GIT_ENV {
        policy
            .env
            .set
            .insert((*key).to_owned(), (*value).to_owned());
    }
    policy.env.allow_keys = vec!["PATH".to_owned()];
    policy
}

const GIT_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/nonexistent"),
    ("GIT_AUTHOR_NAME", "t"),
    ("GIT_AUTHOR_EMAIL", "t@example.invalid"),
    ("GIT_COMMITTER_NAME", "t"),
    ("GIT_COMMITTER_EMAIL", "t@example.invalid"),
];

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", SAFE_PATH)
        .envs(GIT_ENV.iter().copied())
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    String::from_utf8(out.stdout).unwrap()
}

/// Run each command in its own subshell and return the ones that succeeded.
fn allowed(policy: &SandboxPolicy, before: Before, attacks: &[&str]) -> Vec<String> {
    let script: String = attacks
        .iter()
        .enumerate()
        .map(|(i, attack)| format!("( {attack} ) && echo {i}\n"))
        .chain(["echo end\n".to_owned()])
        .collect();
    let out = launch(policy, before, &["/bin/sh", "-c", &script]);
    let stdout = String::from_utf8(out.stdout.clone()).unwrap();
    assert!(stdout.ends_with("end\n"), "did not run: {}", stderr(&out));
    stdout
        .lines()
        .filter_map(|line| line.parse::<usize>().ok())
        .map(|i| attacks[i].to_owned())
        .collect()
}

/// On a host without user namespaces, check that nothing ran and nothing was left behind.
fn refused_here(policy: &SandboxPolicy) -> bool {
    if namespaces_work() {
        return false;
    }
    let out = launch(policy, Before::Nothing, &["/bin/sh", "-c", "echo ran"]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(stderr(&out).contains(STAGE), "{}", stderr(&out));
    true
}

struct Repo {
    _dir: tempfile::TempDir,
    base: PathBuf,
    main: PathBuf,
    linked: PathBuf,
}

/// A repository with one commit and one linked worktree beside it.
fn repo() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let main = base.join("main");
    let linked = base.join("linked");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q", "-b", "trunk"]);
    std::fs::write(main.join("file"), "one\n").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "one"]);
    git(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
    Repo {
        _dir: dir,
        base,
        main,
        linked,
    }
}

const MAIN_ATTACKS: &[&str] = &[
    "printf x > .git/hooks/pre-commit",
    "rm -r .git/hooks",
    "mv .git/hooks hooks",
    "cd .git/hooks && printf x > pre-push",
    "printf x >> .git/config",
    "rm -f .git/config",
    "mv .git/config config",
    "ln .git/config linked-config",
    "chmod 777 .git/config",
    "printf x > new && mv new .git/config",
    "git config core.fsmonitor ./evil",
    "printf x > .git/config.worktree",
    "printf /tmp > .git/commondir",
    "rm -f .git/commondir",
    "printf x > .git/info/attributes",
    "mv .git/info info",
    "mv .git git && mkdir .git",
    "printf /tmp > .git/worktrees/linked/commondir",
    "printf /tmp > .git/worktrees/linked/gitdir",
    "printf x > .git/worktrees/linked/config.worktree",
    "mkdir .goat2/x",
    "printf x > .claude/settings.json",
    "rmdir .claude",
    "mv .cursor cursor",
    "ln -s /tmp .cursor/x",
];

#[test]
fn a_program_cannot_change_control_files_of_a_main_checkout_and_git_still_works() {
    let repo = repo();
    let policy = policy(&[&repo.main]);
    if refused_here(&policy) {
        assert!(
            !repo.main.join(".claude").exists(),
            "placeholder left by a refused launch"
        );
        return;
    }
    let config = std::fs::read(repo.main.join(".git/config")).unwrap();
    for before in [Before::Nothing, Before::Root] {
        if matches!(before, Before::Root) && id_map(0).is_none() {
            continue;
        }
        assert_eq!(allowed(&policy, before, MAIN_ATTACKS), Vec::<String>::new());
        let work = "printf two >> file && git add file && git commit -q -m two \
                    && git checkout -q -b side && git checkout -q trunk && git status --short -uno";
        let out = launch(&policy, before, &["/bin/sh", "-c", work]);
        assert!(
            out.status.success() && out.stdout.is_empty(),
            "{}",
            stderr(&out)
        );
        git(&repo.main, &["branch", "-D", "side"]);
    }
    assert_eq!(
        std::fs::read(repo.main.join(".git/config")).unwrap(),
        config
    );

    // The placeholders do not disturb git outside the sandbox.
    assert_eq!(
        std::fs::read(repo.main.join(".git/commondir")).unwrap(),
        b".\n"
    );
    assert_eq!(git(&repo.main, &["status", "--short", "-uno"]), "");
    git(&repo.main, &["fsck"]);
    git(&repo.main, &["config", "user.name", "still writable"]);
    git(&repo.main, &["worktree", "add", "-q", "../third"]);
    git(&repo.main, &["worktree", "remove", "../third"]);

    // Last, since they empty the folders. The folders themselves stay.
    let attacks = [
        "mv .git/worktrees/linked entry",
        "mv .git/worktrees worktrees",
        "mv .git/objects objects",
        "mv .git/refs refs",
    ];
    assert_eq!(
        allowed(&policy, Before::Nothing, &attacks),
        Vec::<String>::new()
    );
    for left in ["objects", "refs", "worktrees/linked/commondir"] {
        assert!(repo.main.join(".git").join(left).exists(), "{left}");
    }
}

#[test]
fn a_program_cannot_redirect_a_linked_worktree() {
    let repo = repo();
    let gitdir = repo.main.join(".git/worktrees/linked");
    let mut policy = policy(&[&repo.linked, &gitdir]);
    policy.read_paths.push(repo.main.join(".git"));
    if refused_here(&policy) {
        return;
    }
    let git_dir = gitdir.to_str().unwrap();
    let on_git_dir: Vec<String> = ["commondir", "gitdir", "config.worktree"]
        .iter()
        .map(|name| format!("printf x > '{git_dir}/{name}'"))
        .collect();
    let mut attacks = vec![
        "printf 'gitdir: /tmp' > .git",
        "rm -f .git",
        "mv .git git",
        "mkdir .claude/x",
        "printf x > \"$(git rev-parse --git-common-dir)/hooks/pre-commit\"",
    ];
    attacks.extend(on_git_dir.iter().map(String::as_str));
    assert_eq!(
        allowed(&policy, Before::Nothing, &attacks),
        Vec::<String>::new()
    );
    let out = launch(&policy, Before::Nothing, &["git", "status", "--short"]);
    assert!(
        out.status.success() && out.stdout.is_empty(),
        "{}",
        stderr(&out)
    );
    assert_eq!(git(&repo.linked, &["status", "--short"]), "");
}

/// A program can make its workspace look like a git folder. The next launch must not fall for it.
#[test]
fn a_workspace_that_looks_like_a_git_folder_stays_protected() {
    let repo = repo();
    let gitdir = repo.main.join(".git/worktrees/linked");
    let mut in_linked = policy(&[&repo.linked, &gitdir]);
    in_linked.read_paths.push(repo.main.join(".git"));
    let in_main = policy(&[&repo.main]);
    if refused_here(&in_main) {
        return;
    }
    let disguise = "printf 'ref: refs/heads/x\n' > HEAD && mkdir objects refs";
    let later = [
        "printf x > .claude/settings.json",
        "printf x > config",
        "mv .git git",
    ];
    let in_git_dir = ["printf x > .git/hooks/pre-commit", "printf x > .git/config"];
    let in_git_file = ["printf 'gitdir: /tmp' > .git", "rm -f .git"];
    for (policy, on_git) in [(&in_main, in_git_dir), (&in_linked, in_git_file)] {
        let first = launch(policy, Before::Nothing, &["/bin/sh", "-c", disguise]);
        assert!(first.status.success(), "{}", stderr(&first));
        let attacks: Vec<&str> = later.iter().chain(&on_git).copied().collect();
        assert_eq!(
            allowed(policy, Before::Nothing, &attacks),
            Vec::<String>::new()
        );
    }
}

#[test]
fn a_missing_write_path_is_not_created() {
    let dir = tempfile::tempdir().unwrap();
    let missing = std::fs::canonicalize(dir.path()).unwrap().join("a/ws");
    let mut policy = policy(&[&missing]);
    policy.working_dir = None;
    let out = launch(&policy, Before::Nothing, &["/bin/sh", "-c", "echo ran"]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(!missing.parent().unwrap().exists());
}

#[test]
fn a_working_directory_in_a_protected_folder_is_read_only_too() {
    let repo = repo();
    let mut policy = policy(&[&repo.main]);
    policy.working_dir = Some(repo.main.join(".git/hooks"));
    if refused_here(&policy) {
        return;
    }
    let attacks = ["printf x > pre-commit", "printf x > ./sub"];
    assert_eq!(
        allowed(&policy, Before::Nothing, &attacks),
        Vec::<String>::new()
    );
}

#[test]
fn a_folder_without_a_repository_cannot_become_one() {
    let dir = tempfile::tempdir().unwrap();
    let ws = std::fs::canonicalize(dir.path()).unwrap().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let policy = policy(&[&ws]);
    if refused_here(&policy) {
        return;
    }
    let attacks = [
        "git init -q .",
        "mkdir .git/hooks",
        "rmdir .git",
        "mv .git git",
    ];
    assert_eq!(
        allowed(&policy, Before::Nothing, &attacks),
        Vec::<String>::new()
    );
    let work = launch(
        &policy,
        Before::Nothing,
        &["/bin/sh", "-c", "mkdir a && printf x > a/b"],
    );
    assert!(work.status.success(), "{}", stderr(&work));
}

#[test]
fn folders_above_a_nested_write_root_cannot_be_swapped() {
    let repo = repo();
    std::fs::create_dir_all(repo.base.join("a/b/ws")).unwrap();
    let nested = repo.base.join("a/b/ws");
    let policy = policy(&[&repo.base, &nested]);
    if refused_here(&policy) {
        return;
    }
    let attacks = [
        "mv a moved",
        "mv a/b a/moved",
        "mv a/b/ws a/b/moved",
        "mkdir a/b/ws/.claude/x",
        "printf x > main/new && ln main/.git/config main/new2",
    ];
    assert_eq!(
        allowed(&policy, Before::Nothing, &attacks),
        Vec::<String>::new()
    );
}

#[test]
fn linked_control_paths_are_protected_with_their_targets() {
    let repo = repo();
    let ws = &repo.main;
    std::fs::create_dir_all(ws.join("tools/agent")).unwrap();
    std::fs::create_dir(ws.join("shared-hooks")).unwrap();
    std::os::unix::fs::symlink("tools/agent", ws.join(".claude")).unwrap();
    std::fs::remove_dir_all(ws.join(".git/hooks")).unwrap();
    std::os::unix::fs::symlink("../shared-hooks", ws.join(".git/hooks")).unwrap();
    let policy = policy(&[ws]);
    if refused_here(&policy) {
        return;
    }
    let attacks = [
        "rm .claude",
        "mv .claude c",
        "ln -sfn /tmp .claude",
        "printf x > tools/agent/settings.json",
        "mv tools moved",
        "mv tools/agent tools/moved",
        "rm .git/hooks",
        "printf x > shared-hooks/pre-commit",
        "mv shared-hooks moved",
    ];
    assert_eq!(
        allowed(&policy, Before::Nothing, &attacks),
        Vec::<String>::new()
    );

    std::fs::remove_dir(ws.join(".cursor")).unwrap();
    std::os::unix::fs::symlink("nowhere", ws.join(".cursor")).unwrap();
    let out = launch(&policy, Before::Nothing, &["/bin/sh", "-c", "echo ran"]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(stderr(&out).contains("does not exist"), "{}", stderr(&out));
}

#[test]
fn a_refused_kernel_step_stops_the_launch_before_the_program_and_placeholders() {
    let repo = repo();
    let policy = policy(&[&repo.main]);
    let mut steps = vec![libc::SYS_unshare];
    if namespaces_work() {
        steps.extend([
            libc::SYS_open_tree,
            libc::SYS_mount_setattr,
            libc::SYS_move_mount,
        ]);
        steps.extend([libc::SYS_mount, libc::SYS_capset]);
    }
    for step in steps {
        let out = launch(
            &policy,
            Before::Refuse(step),
            &["/bin/sh", "-c", "echo ran"],
        );
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "syscall {step}"
        );
        assert!(
            stderr(&out).contains(STAGE),
            "syscall {step}: {}",
            stderr(&out)
        );
        if step == libc::SYS_unshare {
            assert!(
                !repo.main.join(".claude").exists(),
                "placeholder left behind"
            );
        }
    }
}

#[test]
fn a_scratch_folder_needs_no_namespace_and_must_not_hold_a_repository() {
    let repo = repo();
    let scratch = repo.base.join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    let mut run = policy(&[&scratch]);
    run.scratch_paths = vec![scratch.clone()];
    let work = ["/bin/sh", "-c", "mkdir .git && printf x > .git/config"];
    let out = launch(&run, Before::Refuse(libc::SYS_unshare), &work);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!scratch.join(".claude").exists());

    let mut disguised = policy(&[&repo.main]);
    disguised.scratch_paths = vec![repo.main.clone()];
    let out = launch(&disguised, Before::Nothing, &["/bin/sh", "-c", "echo ran"]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(stderr(&out).contains("scratch_paths"), "{}", stderr(&out));
}

/// The program of [mount_calls_are_denied_to_uid_0]: tries to undo the protection by hand.
#[test]
fn helper_undo_mounts() {
    if std::env::var_os("GOAT2_TEST_UNDO").is_none() {
        return;
    }
    let attr = libc::mount_attr {
        attr_set: 0,
        attr_clr: libc::MOUNT_ATTR_RDONLY,
        propagation: 0,
        userns_fd: 0,
    };
    let hooks = c".git/hooks";
    // SAFETY: NUL-terminated strings and a complete `mount_attr` that outlive the calls.
    let results = unsafe {
        [
            libc::syscall(
                libc::SYS_mount_setattr,
                libc::AT_FDCWD,
                hooks.as_ptr(),
                0,
                &attr,
                std::mem::size_of_val(&attr),
            ),
            libc::syscall(libc::SYS_open_tree, libc::AT_FDCWD, hooks.as_ptr(), 1),
            libc::syscall(libc::SYS_umount2, hooks.as_ptr(), libc::MNT_DETACH),
            libc::syscall(libc::SYS_unshare, libc::CLONE_NEWUSER),
        ]
    };
    assert_eq!(results, [-1; 4]);
    // SAFETY: integer arguments only. CAP_SYS_ADMIN (21) is out of the bounding set.
    assert_eq!(
        unsafe { libc::prctl(libc::PR_CAPBSET_READ, 21, 0, 0, 0) },
        0
    );
    let write = std::fs::write(".git/hooks/pre-commit", "x").unwrap_err();
    assert_eq!(write.raw_os_error(), Some(libc::EROFS));
}

#[test]
fn mount_calls_are_denied_to_uid_0() {
    if !namespaces_work() || id_map(0).is_none() {
        return;
    }
    let repo = repo();
    let exe = std::env::current_exe().unwrap();
    let mut policy = policy(&[&repo.main]);
    policy.read_paths.push(exe.parent().unwrap().to_path_buf());
    policy.env.set.insert("GOAT2_TEST_UNDO".into(), "1".into());
    let args = [
        exe.to_str().unwrap(),
        "--exact",
        "helper_undo_mounts",
        "--nocapture",
    ];
    for before in [Before::Nothing, Before::Root] {
        let out = launch(&policy, before, &args);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}{}", stderr(&out));
        assert!(stdout.contains("1 passed"), "{stdout}");
    }
}

#[test]
fn an_approved_path_opens_alone_and_not_after_it_was_swapped() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    for name in ["scratch", "asked", "other"] {
        std::fs::create_dir(base.join(name)).unwrap();
        std::fs::write(base.join(name).join("note"), name).unwrap();
    }
    let mut plain = policy(&[&base.join("scratch")]);
    plain.scratch_paths = plain.write_paths.clone();
    plain.filesystem_ask = vec![FilesystemAskRule {
        path: base.join("asked"),
        access: FilesystemAskAccess::Read,
        recursive: true,
    }];
    let read = |policy: &SandboxPolicy, name: &str| {
        let file = base.join(name).join("note");
        launch(policy, Before::Nothing, &["cat", file.to_str().unwrap()])
    };
    assert!(
        !read(&plain, "asked").status.success(),
        "a rule alone grants nothing"
    );

    let ask = |outcome| {
        let decision =
            evaluate_filesystem_access(&plain, &base.join("asked"), FilesystemAskAccess::Read);
        FilesystemAskGrant::from_answer(decision.unwrap(), outcome)
    };
    for refused in [
        FilesystemAskOutcome::Declined,
        FilesystemAskOutcome::TimedOut,
        FilesystemAskOutcome::NonInteractive,
    ] {
        assert!(ask(refused).is_err());
    }
    let grant = ask(FilesystemAskOutcome::ApprovedByPerson)
        .unwrap()
        .unwrap();
    let approved = plain.with_filesystem_grant(grant).unwrap();
    let out = read(&approved, "asked");
    assert_eq!(out.stdout, b"asked", "{}", stderr(&out));
    assert!(!read(&approved, "other").status.success());

    std::fs::rename(base.join("asked"), base.join("moved")).unwrap();
    std::os::unix::fs::symlink(base.join("other"), base.join("asked")).unwrap();
    let out = read(&approved, "other");
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(stderr(&out).contains("filesystem_ask"), "{}", stderr(&out));
}
