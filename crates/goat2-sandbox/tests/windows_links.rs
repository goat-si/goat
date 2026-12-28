//! Links and drive letters of a real Windows that stand for a network share, and their harmless twins.
//!
//! The share is on 192.0.2.1, an address for documentation that nobody answers. Where packets to it vanish, a look takes
//! many seconds, and a quick answer shows that nothing looked. Where the network refuses them at once, it does not.

#![cfg(windows)]

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use goat2_sandbox::workspace_protect::resolve_workspace_protection;
use goat2_sandbox::{
    ContainerBindMountSpec, ContainerStartGuard, ExecExecutionMode, FilesystemAskAccess,
    PermissionCeiling, SandboxPolicy, build_windows_plan, build_windows_plan_for_profile,
    check_windows_launch, evaluate_filesystem_access, spawn_isolated_windows_process,
    validate_windows_file_link_target,
};
use windows_sys::Win32::Storage::FileSystem::{
    DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION,
    DefineDosDeviceW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, GetLogicalDrives,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

const SHARE: &str = r"\??\UNC\192.0.2.1\goat2-no-share";
const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
/// Less than Windows waits for a server that does not answer.
const AT_ONCE: Duration = Duration::from_secs(10);

/// Make "link" a junction to "target", a name of the NT kind. "mklink /J" makes none to a share.
fn junction(link: &Path, target: &str) {
    std::fs::create_dir(link).unwrap();
    let name: Vec<u8> = target.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let length = name.len() as u16;
    let mut data = 0xA000_0003_u32.to_le_bytes().to_vec();
    // The length of the rest, a reserved field, and place and length of the two names, each with a NUL behind it.
    for number in [length + 12, 0, 0, length, length + 2, 0] {
        data.extend(number.to_le_bytes());
    }
    data.extend(name);
    data.extend([0; 4]);
    let folder: File = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(link)
        .unwrap();
    let mut answered = 0;
    // SAFETY: a live handle, input of the stated size and an out pointer.
    let done = unsafe {
        DeviceIoControl(
            folder.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            data.len() as u32,
            null_mut(),
            0,
            &mut answered,
            null_mut(),
        )
    };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
}

fn nt(path: &Path) -> String {
    format!(
        r"\??\{}",
        path.to_str().unwrap().trim_start_matches(r"\\?\")
    )
}

/// Held by each test that makes drive letters, to its end, so that none takes one another test just gave back.
fn letters() -> MutexGuard<'static, ()> {
    static LETTERS: Mutex<()> = Mutex::new(());
    LETTERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A drive letter of this logon session.
struct Drive {
    name: Vec<u16>,
    target: Vec<u16>,
    letter: char,
}

impl Drive {
    fn new(target: &str) -> Self {
        // SAFETY: no arguments.
        let used = unsafe { GetLogicalDrives() };
        let free = (b'H'..=b'Y')
            .rev()
            .find(|letter| used & (1 << (letter - b'A')) == 0);
        let letter = char::from(free.expect("a free drive letter"));
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let drive = Self {
            name: wide(&format!("{letter}:")),
            target: wide(target),
            letter,
        };
        assert!(drive.define(0), "{}", std::io::Error::last_os_error());
        drive
    }

    fn define(&self, more: u32) -> bool {
        let flags = DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM | more;
        // SAFETY: two NUL-terminated names.
        unsafe { DefineDosDeviceW(flags, self.name.as_ptr(), self.target.as_ptr()) != 0 }
    }

    fn path(&self, rest: &str) -> PathBuf {
        PathBuf::from(format!(r"{}:\{rest}", self.letter))
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        self.define(DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE);
    }
}

struct Bench {
    _root: tempfile::TempDir,
    ws: PathBuf,
    other: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(root.path()).unwrap();
        let base = PathBuf::from(base.to_str().unwrap().trim_start_matches(r"\\?\"));
        let (ws, other) = (base.join("ws"), base.join("other"));
        std::fs::create_dir(&ws).unwrap();
        std::fs::create_dir_all(other.join("repo")).unwrap();
        Self {
            _root: root,
            ws,
            other,
        }
    }
}

fn writing(path: &Path) -> SandboxPolicy {
    SandboxPolicy {
        write_paths: vec![path.to_path_buf()],
        ..Default::default()
    }
}

/// Every way into the crate that takes a path answers at once, and with a refusal.
#[track_caller]
fn assert_refused_everywhere(path: &Path) {
    type Ask<'a> = Box<dyn Fn() -> Result<(), String> + 'a>;
    fn done<T>(answer: Result<T, impl std::fmt::Display>) -> Result<(), String> {
        answer.map(drop).map_err(|error| error.to_string())
    }
    let field = |put: fn(&mut SandboxPolicy, PathBuf)| {
        let mut policy = SandboxPolicy::default();
        put(&mut policy, path.to_path_buf());
        policy
    };
    let mount = |source: &Path, roots: &[PathBuf]| {
        let spec = ContainerBindMountSpec {
            source: source.to_path_buf(),
            target: PathBuf::from("/work"),
            read_only: true,
        };
        done(ContainerStartGuard::pin_mounts(&[spec], roots))
    };
    let shell = std::env::var("COMSPEC").unwrap();
    let start = |line: &str, folder: Option<&Path>| {
        done(spawn_isolated_windows_process(
            &SandboxPolicy::default(),
            line,
            folder,
            &[],
        ))
    };
    let here = std::env::temp_dir();
    let tool = path.join("tool").to_str().unwrap().to_owned();
    let asks: Vec<(&str, Ask)> = vec![
        (
            "read_paths",
            Box::new(|| done(field(|p, path| p.read_paths.push(path)).validate())),
        ),
        ("write_paths", Box::new(|| done(writing(path).validate()))),
        (
            "working_dir",
            Box::new(|| done(field(|p, path| p.working_dir = Some(path)).validate())),
        ),
        (
            "masked_paths",
            Box::new(|| done(field(|p, path| p.masked_paths.push(path)).validate())),
        ),
        (
            "plan",
            Box::new(|| done(build_windows_plan(&writing(path)))),
        ),
        (
            "launch",
            Box::new(|| done(check_windows_launch(&writing(path)))),
        ),
        (
            "profile",
            Box::new(|| {
                done(build_windows_plan_for_profile(
                    &SandboxPolicy::default(),
                    Some(path),
                ))
            }),
        ),
        (
            "link target",
            Box::new(|| {
                done(validate_windows_file_link_target(
                    "link_target",
                    path.to_str().unwrap(),
                ))
            }),
        ),
        (
            "program",
            Box::new(|| start(&format!("\"{tool}.exe\""), None)),
        ),
        (
            "program without its ending",
            Box::new(|| start(&tool, None)),
        ),
        (
            "folder of a program",
            Box::new(|| start(&format!("\"{shell}\" /c exit"), Some(path))),
        ),
        ("mount", Box::new(|| mount(path, &[]))),
        (
            "root of mounts",
            Box::new(|| mount(&here, &[path.to_path_buf()])),
        ),
        (
            "filesystem access",
            Box::new(|| {
                done(evaluate_filesystem_access(
                    &SandboxPolicy::default(),
                    path,
                    FilesystemAskAccess::Read,
                ))
            }),
        ),
        (
            "folder of an approval",
            Box::new(|| {
                done(goat2_sandbox::AllowOnceGrant::issue_direct(
                    "approval",
                    path,
                    ExecExecutionMode::Sandboxed,
                    PermissionCeiling::ApprovalRequired,
                ))
            }),
        ),
    ];
    let mut open = Vec::new();
    for (name, ask) in asks {
        let started = Instant::now();
        let answer = ask();
        let took = started.elapsed();
        let known = answer
            .as_ref()
            .is_err_and(|error| error.contains("network share"));
        if !known || took >= AT_ONCE {
            open.push(format!("{name}: {answer:?} after {took:?}"));
        }
    }
    assert!(
        open.is_empty(),
        "{path:?} is not refused as a share by {open:#?}"
    );
}

#[test]
fn a_link_to_a_share_is_refused_at_once() {
    let bench = Bench::new();
    let link = bench.ws.join("link");
    junction(&link, SHARE);
    assert_refused_everywhere(&link);
    assert_refused_everywhere(&link.join("deep"));
    // Behind a harmless one.
    let second = bench.other.join("second");
    junction(&second, &nt(&bench.ws));
    assert_refused_everywhere(&second.join("link"));

    let symlink = bench.ws.join("symlink");
    match std::os::windows::fs::symlink_dir(r"\\192.0.2.1\goat2-no-share", &symlink) {
        Ok(()) => assert_refused_everywhere(&symlink),
        // ERROR_PRIVILEGE_NOT_HELD: only with developer mode or as administrator.
        Err(error) if error.raw_os_error() == Some(1314) => {
            eprintln!("NOT RUN: symbolic link, this user may not make one");
        }
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn a_drive_letter_of_a_share_is_refused_at_once() {
    let _letters = letters();
    let mapped = r"\Device\Mup\;LanmanRedirector\;Q:0000000000000001\192.0.2.1\goat2-no-share";
    for target in [SHARE, mapped] {
        let drive = Drive::new(target);
        assert_refused_everywhere(&drive.path("repo"));
        let bench = Bench::new();
        let link = bench.ws.join("link");
        junction(&link, &format!(r"\??\{}:\repo", drive.letter));
        assert_refused_everywhere(&link);
    }
}

/// Without quotes Windows tries the name up to each blank in turn.
#[test]
fn a_program_behind_a_link_is_found_as_windows_finds_it() {
    let bench = Bench::new();
    let folder = bench.ws.join("a folder with blanks");
    std::fs::create_dir(&folder).unwrap();
    junction(&folder.join("link"), SHARE);
    let start = |line: &str| {
        spawn_isolated_windows_process(&SandboxPolicy::default(), line, None, &[]).map(drop)
    };
    for tool in ["tool", "tool.exe", "tool --version"] {
        let line = format!(r"{}\link\{tool}", folder.display());
        let error = start(&line).unwrap_err().to_string();
        assert!(error.contains("network share"), "{line}: {error}");
    }
    // A program that is there ends the search, and what follows is no name of one.
    let shell = std::env::var("COMSPEC").unwrap();
    for line in [
        format!(r"{shell} /c rem \\192.0.2.1\goat2-no-share\x"),
        format!("{} /c rem a:b", shell.trim_end_matches(".exe")),
    ] {
        start(&line).unwrap_or_else(|error| panic!("{line}: {error}"));
    }
}

/// Started by the test below, in a folder that holds the links "far" and "near".
#[test]
#[ignore = "only in the folder that the other test makes"]
fn one_word_in_the_folder_of_this_process() {
    let look = |name| validate_windows_file_link_target("link_target", name);
    let error = look("far").unwrap_err().to_string();
    assert!(error.contains("network share"), "{error}");
    look("near").unwrap();
    // Windows looks for a program with a bare name in other places.
    validate_windows_file_link_target("program", "far").unwrap();
}

#[test]
fn a_path_of_one_word_is_followed_too() {
    let bench = Bench::new();
    junction(&bench.ws.join("far"), SHARE);
    junction(&bench.ws.join("near"), &nt(&bench.other));
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "one_word_in_the_folder_of_this_process",
            "--ignored",
        ])
        .current_dir(&bench.ws)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
}

#[test]
fn links_in_a_repository_are_read_and_not_followed_to_a_share() {
    let _letters = letters();
    let refused = |bench: &Bench| {
        let started = Instant::now();
        let answer = resolve_workspace_protection(&writing(&bench.ws));
        let error = answer.expect_err("a link to a share").to_string();
        assert!(error.contains("network share"), "{error}");
        assert!(started.elapsed() < AT_ONCE, "{:?}", started.elapsed());
    };
    for name in [".git", ".claude"] {
        let bench = Bench::new();
        junction(&bench.ws.join(name), SHARE);
        refused(&bench);
    }
    // The store of a repository, which is asked for with links followed.
    let bench = Bench::new();
    let git = bench.ws.join(".git");
    std::fs::create_dir(&git).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    junction(&git.join("objects"), SHARE);
    refused(&bench);
    // A ".git" file that names a share, a link to one and a drive that is one.
    let drive = Drive::new(SHARE);
    let bench = Bench::new();
    junction(&bench.ws.join("link"), SHARE);
    for target in [
        "//192.0.2.1/goat2-no-share".to_owned(),
        "link/worktrees/x".to_owned(),
        format!("{}:/worktrees/x", drive.letter),
    ] {
        std::fs::write(bench.ws.join(".git"), format!("gitdir: {target}\n")).unwrap();
        refused(&bench);
    }
}

/// A person's own folders may lie on a server. They are hidden under their name here, and nothing looks at them.
#[test]
fn a_home_with_folders_on_a_share_still_makes_a_plan() {
    let bench = Bench::new();
    let home = bench.other.join("home");
    std::fs::create_dir(&home).unwrap();
    for name in ["Documents", ".ssh"] {
        junction(&home.join(name), SHARE);
    }
    // A drive that is not connected.
    let _letters = letters();
    let away = Drive::new(SHARE).letter;
    junction(&home.join(".aws"), &format!(r"\??\{away}:\aws"));
    let started = Instant::now();
    let plan = build_windows_plan_for_profile(&writing(&bench.ws), Some(&home)).unwrap();
    for name in ["Documents", ".ssh"] {
        assert!(plan.credential_masks.contains(&home.join(name)), "{name}");
    }
    let mut check = Command::new(env!("CARGO_BIN_EXE_goat2-sandbox-exec"))
        .args(["--policy-stdin", "--check-only"])
        .env("USERPROFILE", &home)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let policy = serde_json::to_vec(&writing(&bench.ws)).unwrap();
    check.stdin.take().unwrap().write_all(&policy).unwrap();
    let out = check.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(started.elapsed() < AT_ONCE, "{:?}", started.elapsed());
}

#[test]
fn folders_links_and_drives_of_this_computer_stay_usable() {
    let _letters = letters();
    let bench = Bench::new();
    let link = bench.ws.join("link");
    junction(&link, &nt(&bench.other));
    let drive = Drive::new(&nt(&bench.other));
    let verbatim = PathBuf::from(format!(r"\\?\{}", bench.ws.display()));
    for path in [
        bench.ws.clone(),
        verbatim,
        link.join("repo"),
        drive.path("repo"),
        // Not there yet.
        bench.ws.join(r"new\folder"),
        link.join("new"),
    ] {
        let policy = writing(&path);
        policy.validate().unwrap_or_else(|error| panic!("{error}"));
        build_windows_plan(&policy).unwrap_or_else(|error| panic!("{error}"));
        check_windows_launch(&policy).unwrap_or_else(|error| panic!("{error}"));
    }
    // A link inside a workspace is found under its own name, and its target where it is.
    std::fs::create_dir(bench.ws.join("settings")).unwrap();
    junction(&bench.ws.join(".claude"), &nt(&bench.ws.join("settings")));
    let protection = resolve_workspace_protection(&writing(&bench.ws)).unwrap();
    for name in [".claude", "settings"] {
        let path = bench.ws.join(name);
        assert!(
            protection.read_only.iter().any(|entry| entry.path == path),
            "{name}: {protection:?}"
        );
    }
    let shell = std::env::var("COMSPEC").unwrap();
    for line in [
        format!("\"{shell}\" /c exit"),
        format!("{shell} /c exit"),
        "cmd /c exit".to_owned(),
    ] {
        let folder = Some(link.as_path());
        let started = spawn_isolated_windows_process(&SandboxPolicy::default(), &line, folder, &[]);
        started.unwrap_or_else(|error| panic!("{line}: {error}"));
    }
}

#[test]
fn a_link_to_nothing_and_a_drive_that_is_not_there_are_refused() {
    let _letters = letters();
    let bench = Bench::new();
    let link = bench.ws.join("link");
    junction(&link, &nt(&bench.other.join("gone")));
    let error = writing(&link).validate().unwrap_err().to_string();
    assert!(error.contains("leads to nothing"), "{error}");
    let gone = Drive::new(&nt(&bench.other)).path("repo");
    let error = writing(&gone).validate().unwrap_err().to_string();
    assert!(error.contains("this drive"), "{error}");
    // A ".claude" that leads to nothing is protected as before.
    junction(&bench.ws.join(".claude"), &nt(&bench.ws.join("later")));
    resolve_workspace_protection(&writing(&bench.ws)).unwrap();
}
