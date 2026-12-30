//! Starting a program inside a folder that is already open (Unix), whatever happens to its path meanwhile.
//!
//! std's Command has no fchdir, and a pre_exec hook would make it fork instead of posix_spawn: on macOS a fork while another host
//! thread is inside a libSystem once-initializer can abort the child before exec (goat2-engine-acp process.rs). So the start is a
//! posix_spawn with an fchdir action on the open folder (macOS 10.15+, glibc 2.29+), and a fork only where that action is missing.
//!
//! The caller makes the posix_spawn call itself, inside [spawn_locked](crate::spawn_guard::spawn_locked): the list of program
//! starts (goat2-host/tests/vault_fence_starts.rs) and the ratchet unlocked-spawns-and-pipes look for it there in the source.
#![cfg(unix)]

use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

#[cfg(any(not(target_os = "macos"), test))]
use fork_fallback::spawn_with_fork_fchdir;

/// The absolute paths to try for `program`: one with a slash is taken from the host's cwd, a bare name is searched in `path_var`
/// (the host's PATH). The child changes folder before it runs the program, so nothing here may depend on its cwd: relative and
/// empty entries of PATH are left out, or a repository could supply the git that runs in it.
fn program_candidates(program: &Path, path_var: Option<OsString>) -> io::Result<Vec<PathBuf>> {
    if program.components().count() > 1 || program.is_absolute() {
        return Ok(vec![std::path::absolute(program)?]);
    }
    // With PATH unset, execvp searches confstr(_CS_PATH): /bin:/usr/bin (glibc), /usr/bin:/bin (macOS).
    let default = if cfg!(target_os = "macos") {
        "/usr/bin:/bin"
    } else {
        "/bin:/usr/bin"
    };
    let found = crate::path_env::executable_folders(&path_var.unwrap_or_else(|| default.into()))
        .filter_map(|dir| std::path::absolute(dir.join(program)).ok())
        .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.is_file()))
        .collect::<Vec<_>>();
    if found.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(found)
}

type AddFchdirFn =
    unsafe extern "C" fn(*mut libc::posix_spawn_file_actions_t, libc::c_int) -> libc::c_int;

#[cfg(target_os = "macos")]
fn resolve_addfchdir_np() -> Option<AddFchdirFn> {
    Some(libc::posix_spawn_file_actions_addfchdir_np)
}

#[cfg(not(target_os = "macos"))]
fn resolve_addfchdir_np() -> Option<AddFchdirFn> {
    static SYM: std::sync::OnceLock<Option<AddFchdirFn>> = std::sync::OnceLock::new();
    *SYM.get_or_init(|| {
        // SAFETY: RTLD_DEFAULT and a static NUL-terminated symbol name are valid inputs to dlsym. A non-null pointer has
        // the signature of posix_spawn_file_actions_addfchdir_np, int (*)(posix_spawn_file_actions_t *, int).
        unsafe {
            let ptr = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"posix_spawn_file_actions_addfchdir_np".as_ptr(),
            );
            if ptr.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut libc::c_void, AddFchdirFn>(ptr))
            }
        }
    })
}

/// The arguments of one libc posix_spawn call, in its order. They are valid until the closure that got them returns.
pub struct PosixSpawnCall {
    pub pid: *mut libc::pid_t,
    pub path: *const libc::c_char,
    pub actions: *const libc::posix_spawn_file_actions_t,
    pub attr: *const libc::posix_spawnattr_t,
    pub argv: *const *mut libc::c_char,
    pub env: *const *mut libc::c_char,
}

/// A program with its arguments and its whole environment, ready to start in an open folder.
pub struct PinnedCommand {
    candidates: Vec<CString>,
    argv: Vec<CString>,
    env: Vec<CString>,
}

impl PinnedCommand {
    /// NotFound when a bare `program` is nowhere in `path_var`, InvalidInput for a NUL byte in an argument or the environment.
    pub fn new<'a>(
        program: &'a Path,
        path_var: Option<OsString>,
        args: impl IntoIterator<Item = &'a OsStr>,
        env: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> io::Result<Self> {
        let candidates = program_candidates(program, path_var)?
            .into_iter()
            .map(|path| CString::new(path.into_os_string().into_vec()))
            .collect::<Result<_, _>>()?;
        let argv = std::iter::once(program.as_os_str())
            .chain(args)
            .map(|arg| CString::new(arg.as_bytes()))
            .collect::<Result<_, _>>()?;
        let env = env
            .into_iter()
            .map(|(key, value)| CString::new([key.as_bytes(), b"=", value.as_bytes()].concat()))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            candidates,
            argv,
            env,
        })
    }

    /// Starts the program inside `dir`, in a process group of its own, with SIGPIPE at its default (as std gives it), stdin on
    /// /dev/null, and stdout there too unless `stdout` is given. The child is the caller's to reap. `run` is
    /// |call| spawn_locked(|| libc::posix_spawn(call.pid, ...)) and returns what that returns.
    ///
    /// As execvp: a candidate that cannot be run (not executable, a noexec mount, no interpreter line, gone meanwhile) passes the
    /// turn to the next one. When none runs, an EACCES seen on the way wins, so a git that is there but not executable is not
    /// reported as missing.
    ///
    /// Without the fchdir action the fork fallback runs. It has no stdout, so with `stdout` the answer is Unsupported.
    pub fn start(
        &self,
        dir: BorrowedFd<'_>,
        stdout: Option<BorrowedFd<'_>>,
        stderr: BorrowedFd<'_>,
        mut run: impl FnMut(PosixSpawnCall) -> libc::c_int,
    ) -> io::Result<libc::pid_t> {
        let addfchdir = resolve_addfchdir_np();
        if addfchdir.is_none() && stdout.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no posix_spawn_file_actions_addfchdir_np on this system",
            ));
        }
        let (argv, env) = (pointers(&self.argv), pointers(&self.env));
        let mut refused = libc::ENOENT;
        for path in &self.candidates {
            let mut pid: libc::pid_t = 0;
            let rc = match addfchdir {
                Some(addfchdir) => with_actions(dir, stdout, stderr, addfchdir, |actions, attr| {
                    run(PosixSpawnCall {
                        pid: &mut pid,
                        path: path.as_ptr(),
                        actions,
                        attr,
                        argv: argv.as_ptr(),
                        env: env.as_ptr(),
                    })
                }),
                #[cfg(target_os = "macos")]
                None => libc::ENOSYS,
                // SAFETY: the path, both NULL-terminated arrays and the descriptors outlive the call.
                #[cfg(not(target_os = "macos"))]
                None => unsafe {
                    spawn_with_fork_fchdir(
                        path,
                        &argv,
                        &env,
                        dir.as_raw_fd(),
                        stderr.as_raw_fd(),
                        &mut pid,
                    )
                },
            };
            match rc {
                0 => return Ok(pid),
                libc::EACCES => refused = rc,
                libc::ENOEXEC | libc::ENOENT | libc::ENOTDIR | libc::ELOOP => {
                    if refused != libc::EACCES {
                        refused = rc;
                    }
                }
                _ => return Err(io::Error::from_raw_os_error(rc)),
            }
        }
        Err(io::Error::from_raw_os_error(refused))
    }
}

/// A NULL-terminated array for argv or envp, valid as long as `list`.
fn pointers(list: &[CString]) -> Vec<*mut libc::c_char> {
    list.iter()
        .map(|s| s.as_ptr().cast_mut())
        .chain([std::ptr::null_mut()])
        .collect()
}

/// Runs `spawn` with the file actions and attributes of [PinnedCommand::start], and returns its error number or that of the setup.
fn with_actions(
    dir: BorrowedFd<'_>,
    stdout: Option<BorrowedFd<'_>>,
    stderr: BorrowedFd<'_>,
    addfchdir: AddFchdirFn,
    spawn: impl FnOnce(
        *const libc::posix_spawn_file_actions_t,
        *const libc::posix_spawnattr_t,
    ) -> libc::c_int,
) -> libc::c_int {
    let flags = libc::POSIX_SPAWN_SETPGROUP | libc::POSIX_SPAWN_SETSIGDEF;
    // macOS: the child inherits only what the actions set up (stdin, stdout, stderr), never a descriptor another thread made
    // with pipe() or socketpair() and has not marked close-on-exec yet. The actions still run first
    // (fuck-powershell macos-nonatomic-cloexec-spawn-race).
    #[cfg(target_os = "macos")]
    let flags = flags | libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
    let null = c"/dev/null".as_ptr();
    // SAFETY: the actions and attributes are initialized before use and destroyed after it, and the borrowed descriptors are open
    // until this returns.
    unsafe {
        let mut actions: libc::posix_spawn_file_actions_t = std::mem::zeroed();
        let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
        let mut defaults: libc::sigset_t = std::mem::zeroed();
        let mut rc = libc::posix_spawn_file_actions_init(&mut actions);
        if rc != 0 {
            return rc;
        }
        rc = libc::posix_spawnattr_init(&mut attr);
        if rc == 0 {
            libc::sigemptyset(&mut defaults);
            libc::sigaddset(&mut defaults, libc::SIGPIPE);
            rc = [
                libc::posix_spawn_file_actions_addopen(&mut actions, 0, null, libc::O_RDONLY, 0),
                match stdout {
                    Some(out) => {
                        libc::posix_spawn_file_actions_adddup2(&mut actions, out.as_raw_fd(), 1)
                    }
                    None => libc::posix_spawn_file_actions_addopen(
                        &mut actions,
                        1,
                        null,
                        libc::O_WRONLY,
                        0,
                    ),
                },
                libc::posix_spawn_file_actions_adddup2(&mut actions, stderr.as_raw_fd(), 2),
                addfchdir(&mut actions, dir.as_raw_fd()),
                libc::posix_spawnattr_setpgroup(&mut attr, 0),
                libc::posix_spawnattr_setsigdefault(&mut attr, &defaults),
                libc::posix_spawnattr_setflags(&mut attr, flags as _),
            ]
            .into_iter()
            .find(|&step| step != 0)
            .unwrap_or_else(|| spawn(&actions, &attr));
            libc::posix_spawnattr_destroy(&mut attr);
        }
        libc::posix_spawn_file_actions_destroy(&mut actions);
        rc
    }
}

#[cfg(any(not(target_os = "macos"), test))]
mod fork_fallback {
    use std::ffi::CString;
    use std::io::{ErrorKind, Read};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    use crate::spawn_guard::{create_locked, spawn_locked};

    fn last_raw_errno() -> libc::c_int {
        std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO)
    }

    /// fork, fchdir and execve, for systems without posix_spawn_file_actions_addfchdir_np (glibc before 2.29). Returns 0 and
    /// sets `pid`, or returns the error number of the step that failed, with the child reaped. stdin and stdout are /dev/null.
    /// Not for macOS, where only its test runs it.
    ///
    /// # Safety
    /// `argv_ptrs` and `env_ptrs` end with NULL and point to live C strings, and both descriptors are open.
    pub(super) unsafe fn spawn_with_fork_fchdir(
        path: &CString,
        argv_ptrs: &[*mut libc::c_char],
        env_ptrs: &[*mut libc::c_char],
        dir_fd: libc::c_int,
        stderr_fd: libc::c_int,
        pid: &mut libc::pid_t,
    ) -> libc::c_int {
        // The child writes the error number of a failed step here. A started program closes it, because it is close-on-exec.
        let (mut errors, writer) = match create_locked(std::io::pipe) {
            Ok(pipe) => pipe,
            Err(error) => return error.raw_os_error().unwrap_or(libc::EIO),
        };
        let mut writer = OwnedFd::from(writer);
        if writer.as_raw_fd() <= 2 {
            // The child replaces 0, 1 and 2, so the pipe must not be one of them.
            // SAFETY: `writer` is open, and the descriptor made here belongs to nobody else.
            writer = unsafe {
                let moved = libc::fcntl(writer.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3);
                if moved < 0 {
                    return last_raw_errno();
                }
                OwnedFd::from_raw_fd(moved)
            };
        }
        // Only the fork needs the lock: the child has its own descriptors from then on. The child must not leave this closure, or it
        // would unlock the mutex it copied. exec_in_folder ends in execve or _exit, so it runs no destructor either.
        // SAFETY: up to execve or _exit the child calls only async-signal-safe functions, on memory made before the fork.
        let forked = spawn_locked(|| unsafe {
            match libc::fork() {
                0 => {
                    libc::close(errors.as_raw_fd());
                    exec_in_folder(
                        path.as_ptr(),
                        argv_ptrs.as_ptr().cast(),
                        env_ptrs.as_ptr().cast(),
                        dir_fd,
                        stderr_fd,
                        writer.as_raw_fd(),
                    )
                }
                child if child < 0 => Err(last_raw_errno()),
                child => Ok(child),
            }
        });
        // Before the read, which ends when the child's copy is closed too.
        drop(writer);
        let child = match forked {
            Ok(child) => child,
            Err(error) => return error,
        };
        let mut report = [0u8; size_of::<libc::c_int>()];
        let mut got = 0;
        let read = loop {
            match errors.read(&mut report[got..]) {
                Ok(0) => break Ok(got),
                Ok(more) => got += more,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => break Err(error),
            }
        };
        if matches!(read, Ok(0)) {
            *pid = child;
            return 0;
        }
        let mut status = 0;
        // SAFETY: our own child, which failed before or at execve and exits. It is reaped here so that no zombie stays.
        while unsafe { libc::waitpid(child, &mut status, 0) } < 0 && last_raw_errno() == libc::EINTR
        {
        }
        if got == report.len() {
            libc::c_int::from_ne_bytes(report)
        } else {
            libc::EIO
        }
    }

    /// The child of the fork. It must not allocate, lock or unwind.
    unsafe fn exec_in_folder(
        path: *const libc::c_char,
        argv: *const *const libc::c_char,
        env: *const *const libc::c_char,
        dir_fd: libc::c_int,
        stderr_fd: libc::c_int,
        errors: libc::c_int,
    ) -> ! {
        // SAFETY: the caller keeps the C strings, arrays and descriptors valid, and all of this is async-signal-safe.
        unsafe {
            let check = |rc: libc::c_int| {
                if rc < 0 {
                    report_and_exit(errors);
                }
                rc
            };
            let retry = |call: &dyn Fn() -> libc::c_int| loop {
                let rc = call();
                if rc >= 0 || last_raw_errno() != libc::EINTR {
                    return check(rc);
                }
            };
            check(libc::setpgid(0, 0));
            check(libc::fchdir(dir_fd));
            if stderr_fd == 2 {
                check(libc::fcntl(2, libc::F_SETFD, 0));
            } else {
                retry(&|| libc::dup2(stderr_fd, 2));
            }
            for (target, flags) in [(0, libc::O_RDONLY), (1, libc::O_WRONLY)] {
                let null = retry(&|| libc::open(c"/dev/null".as_ptr(), flags));
                if null != target {
                    retry(&|| libc::dup2(null, target));
                    libc::close(null);
                }
            }
            let mut default: libc::sigaction = std::mem::zeroed();
            default.sa_sigaction = libc::SIG_DFL;
            libc::sigemptyset(&mut default.sa_mask);
            check(libc::sigaction(
                libc::SIGPIPE,
                &default,
                std::ptr::null_mut(),
            ));
            libc::execve(path, argv, env);
            report_and_exit(errors)
        }
    }

    /// Writes errno to the pipe and ends the child without running anything of this process.
    unsafe fn report_and_exit(errors: libc::c_int) -> ! {
        let bytes = last_raw_errno().to_ne_bytes();
        let mut written = 0;
        // SAFETY: the rest of `bytes` is readable, and _exit flushes and unwinds nothing.
        unsafe {
            while written < bytes.len() {
                let rest = &bytes[written..];
                let rc = libc::write(errors, rest.as_ptr().cast(), rest.len());
                if rc > 0 {
                    written += rc as usize;
                } else if rc == 0 || last_raw_errno() != libc::EINTR {
                    break;
                }
            }
            libc::_exit(127)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn_guard::{create_locked, spawn_locked};
    use std::io::Read;
    use std::os::fd::AsFd;
    use std::os::unix::fs::{PermissionsExt, symlink};

    /// The stdout of `program` run with `args` in `dir`.
    fn output(path_var: &OsStr, program: &str, args: &[&str], dir: &Path) -> io::Result<String> {
        let args = args.iter().map(OsStr::new);
        let env = [("ONLY".into(), "this".into())];
        let command = PinnedCommand::new(Path::new(program), Some(path_var.into()), args, env)?;
        let folder = std::fs::File::open(dir)?;
        let (mut reader, writer) = create_locked(std::io::pipe)?;
        let stderr = std::io::stderr();
        let pid = command.start(
            folder.as_fd(),
            Some(writer.as_fd()),
            stderr.as_fd(),
            |call| {
                spawn_locked(|| {
                    // SAFETY: the arguments are valid until this closure returns.
                    unsafe {
                        libc::posix_spawn(
                            call.pid,
                            call.path,
                            call.actions,
                            call.attr,
                            call.argv,
                            call.env,
                        )
                    }
                })
            },
        )?;
        drop(writer);
        let mut text = String::new();
        reader.read_to_string(&mut text)?;
        // SAFETY: our own unreaped child.
        assert_eq!(unsafe { libc::waitpid(pid, &mut 0, 0) }, pid);
        Ok(text)
    }

    #[test]
    fn candidates_are_absolute_files_only() {
        let cwd = std::env::current_dir().unwrap();
        let dir = tempfile::tempdir_in(&cwd).unwrap();
        let (folder, real) = (dir.path().join("folder"), dir.path().join("real"));
        std::fs::create_dir_all(folder.join("git")).unwrap();
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("git"), "").unwrap();
        let find = |path_var: &OsStr| program_candidates(Path::new("git"), Some(path_var.into()));
        // No candidates: empty and parent entries, a relative one that does hold a git, and a folder named like the program.
        let path_var = std::env::join_paths([
            Path::new(""),
            real.strip_prefix(&cwd).unwrap(),
            &folder.join("../real"),
            &folder,
            &real,
        ]);
        assert_eq!(find(&path_var.unwrap()).unwrap(), [real.join("git")]);
        let missing = find(folder.as_os_str()).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        // A path with a slash is taken from the host's cwd, and an unset PATH is the system's.
        assert_eq!(
            program_candidates(Path::new("./git"), None).unwrap(),
            [cwd.join("git")]
        );
        let sh = program_candidates(Path::new("sh"), None).unwrap().remove(0);
        assert!([Path::new("/bin/sh"), Path::new("/usr/bin/sh")].contains(&&*sh));
    }

    #[test]
    fn a_nul_byte_is_refused() {
        let start = |arg: &'static str, value: &str| {
            let env = [("KEY".into(), value.into())];
            PinnedCommand::new(Path::new("/bin/sh"), None, [OsStr::new(arg)], env)
                .err()
                .map(|error| error.kind())
        };
        assert_eq!(start("a", "b"), None);
        assert_eq!(start("a\0", "b"), Some(io::ErrorKind::InvalidInput));
        assert_eq!(start("a", "b\0"), Some(io::ErrorKind::InvalidInput));
    }

    #[test]
    fn stdout_comes_back_from_the_open_folder_after_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("here"), "").unwrap();
        let script = "echo here*; echo $ONLY; cat; [ \"$(ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo own";
        let text = output(
            OsStr::new("/usr/bin:/bin"),
            "sh",
            &["-c", script],
            dir.path(),
        )
        .unwrap();
        assert_eq!(text, "here\nthis\nown\n");
    }

    /// The child enters the folder before it runs git, so a relative PATH entry would name a program of that folder.
    #[test]
    fn a_program_that_cannot_run_passes_the_turn_and_eacces_wins() {
        let dir = tempfile::tempdir().unwrap();
        let folders = ["bin", "denied", "garbage", "good"].map(|name| dir.path().join(name));
        for folder in &folders {
            std::fs::create_dir(folder).unwrap();
        }
        let [planted, denied, garbage, good] = &folders;
        symlink("/bin/echo", planted.join("git")).unwrap();
        symlink("/bin/sh", good.join("git")).unwrap();
        std::fs::write(denied.join("git"), "").unwrap();
        std::fs::set_permissions(denied.join("git"), PermissionsExt::from_mode(0o644)).unwrap();
        // Written by a child: a file this process wrote can be busy (ETXTBSY) while another test forks.
        let mut write = std::process::Command::new("/bin/sh");
        write.args(["-c", "printf '\\001\\002 no program' > git; chmod 755 git"]);
        assert!(write.current_dir(garbage).status().unwrap().success());
        let run = |folders: &[&Path]| {
            let path_var = std::env::join_paths(folders).unwrap();
            output(&path_var, "git", &["-c", "echo ran"], dir.path()).map_err(|e| e.raw_os_error())
        };
        let bin = Path::new("bin");
        assert_eq!(run(&[bin, denied, garbage, good]).unwrap(), "ran\n");
        assert_eq!(run(&[garbage]), Err(Some(libc::ENOEXEC)));
        assert_eq!(run(&[denied, garbage]), Err(Some(libc::EACCES)));
    }

    #[test]
    fn the_fork_fallback_starts_in_the_open_folder_and_reports_a_missing_program() {
        let dir = tempfile::tempdir().unwrap();
        let (path, moved) = (dir.path().join("dest"), dir.path().join("moved"));
        std::fs::create_dir(&path).unwrap();
        let folder = std::fs::File::open(&path).unwrap();
        std::fs::rename(&path, &moved).unwrap();
        std::fs::create_dir(&path).unwrap();
        let text = |text: &str| CString::new(text).unwrap();
        let script = "[ -c /dev/fd/0 ] && [ -c /dev/fd/1 ] && n=null-stdio\n\
            { echo \"$ONLY $n $0 $1\"; [ \"$(ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo own; } > report\n\
            echo 'to stderr' >&2";
        let (argv, env) = (
            ["sh", "-c", script, "git", "--flag"].map(text),
            [text("ONLY=this")],
        );
        let start = |program: &str| {
            let (mut reader, writer) = create_locked(std::io::pipe).unwrap();
            let (program, argv, env) = (text(program), pointers(&argv), pointers(&env));
            let (dir_fd, stderr_fd, mut pid) = (folder.as_raw_fd(), writer.as_raw_fd(), 0);
            // SAFETY: the strings, both NULL-terminated arrays and the descriptors outlive the call.
            let rc = unsafe {
                spawn_with_fork_fchdir(&program, &argv, &env, dir_fd, stderr_fd, &mut pid)
            };
            drop(writer);
            let mut stderr = String::new();
            reader.read_to_string(&mut stderr).unwrap();
            (rc, pid, stderr)
        };
        let (rc, pid, stderr) = start("/bin/sh");
        assert_eq!((rc, stderr.as_str()), (0, "to stderr\n"));
        let mut status = -1;
        // SAFETY: our own unreaped child.
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        assert_eq!(status, 0);
        assert!(!path.join("report").exists());
        let report = std::fs::read_to_string(moved.join("report")).unwrap();
        assert_eq!(report, "this null-stdio git --flag\nown\n");
        assert_eq!(start("/no/such/program"), (libc::ENOENT, 0, String::new()));
    }
}
