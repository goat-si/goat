//! Starting git inside the pinned destination folder: posix_spawn with an fchdir action on Unix, the
//! fork fallback where that action is missing, and a plain spawn elsewhere.

use std::path::{Path, PathBuf};

use super::{FolderId, build_clone_env};

/// The destination folder as opened under the claims lock. git is started inside this very folder (Unix: a
/// `posix_spawn` fchdir action on the handle) and clones into `.`, so no rename above it, before or after the spawn,
/// can point git at another folder than the one whose identity the claim pinned.
pub struct PinnedFolder {
    #[cfg(not(unix))]
    path: PathBuf,
    #[cfg(unix)]
    pub(super) handle: std::fs::File,
}

impl PinnedFolder {
    /// Wrap an already-opened and verified directory descriptor (from `open_pinned_destination`).
    #[cfg(unix)]
    pub fn from_owned_fd(fd: std::os::fd::OwnedFd) -> Self {
        Self {
            handle: std::fs::File::from(fd),
        }
    }

    /// Open the folder without following a final symlink (`O_NOFOLLOW | O_DIRECTORY`) and read its
    /// identity from the handle itself.
    pub fn open(path: &Path) -> std::io::Result<(Self, Option<FolderId>)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            let handle = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path)?;
            let meta = handle.metadata()?;
            if !meta.is_dir() {
                return Err(std::io::Error::other(
                    "the destination is no longer a folder",
                ));
            }
            let id = (meta.dev(), meta.ino());
            Ok((Self { handle }, Some(id)))
        }
        #[cfg(not(unix))]
        Ok((
            Self {
                path: path.to_path_buf(),
            },
            None,
        ))
    }

    /// Start git inside this folder with `args`, CLONE_ENV on top of the host's environment, stdin and stdout on
    /// /dev/null and stderr piped back. Unix: in a new process group, by `posix_spawn` with
    /// `posix_spawn_file_actions_addfchdir_np` on the handle (macOS 10.15+, glibc 2.29+). std's Command has no fchdir,
    /// and a pre_exec hook would make it fork instead of posix_spawn: on macOS a fork while another host thread is
    /// inside a libSystem once-initializer can abort the child before exec (goat2-engine-acp `process.rs`).
    #[cfg(unix)]
    pub(super) fn spawn_git(
        &self,
        program: &Path,
        args: &[&std::ffi::OsStr],
    ) -> std::io::Result<(GitChild, std::io::PipeReader)> {
        self.spawn_git_on_path(program, args, std::env::var_os("PATH"))
    }

    /// [Self::spawn_git] behind the Vault fence. The launcher enters this very folder through its handle, and the child is the
    /// caller's to reap, as there.
    #[cfg(unix)]
    pub(super) async fn spawn_git_fenced(
        &self,
        request: goat2_engine_api::vault_fence::FenceRequest,
        program: &Path,
        args: &[&std::ffi::OsStr],
    ) -> std::io::Result<(GitChild, std::io::PipeReader)> {
        use goat2_engine_api::vault_fence::FencedCommand;
        let mut command = FencedCommand::in_folder(request, program, &self.handle)?.args(args);
        let environment = build_clone_env(std::env::vars_os());
        command.as_std_mut().env_clear().envs(environment);
        let child = tokio::task::spawn_blocking(move || command.spawn_std()?.confirm_blocking());
        let mut child = child.await.map_err(std::io::Error::other)??;
        // Git writes nothing there that anybody reads.
        if let Some(mut output) = child.stdout.take() {
            std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        }
        let Some(stderr) = child.stderr.take() else {
            goat2_engine_api::GroupGuard::new(Some(child.id())).kill_now();
            let _ = child.wait();
            return Err(std::io::Error::other("git started without its stderr pipe"));
        };
        let reader = std::io::PipeReader::from(std::os::fd::OwnedFd::from(stderr));
        Ok((GitChild(child.id()), reader))
    }

    /// Where this folder is now, for the policy of the fence.
    #[cfg(unix)]
    pub(super) fn path(&self) -> std::io::Result<PathBuf> {
        super::super::clone_unix_fd::real_path_of_fd(&self.handle)
    }

    /// [Self::spawn_git] with \`path_var\` as the PATH a bare program name is looked up in.
    #[cfg(unix)]
    pub(super) fn spawn_git_on_path(
        &self,
        program: &Path,
        args: &[&std::ffi::OsStr],
        path_var: Option<std::ffi::OsString>,
    ) -> std::io::Result<(GitChild, std::io::PipeReader)> {
        use std::ffi::{CString, OsStr};
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let nul = |_| std::io::Error::from(std::io::ErrorKind::InvalidInput);
        let c = |s: &OsStr| CString::new(s.as_bytes()).map_err(nul);
        // posix_spawn runs the fchdir action before exec, so the program must not depend on the cwd, and a bare name is
        // looked up in the host's PATH here, as posix_spawnp would without reading the environment unlocked.
        let candidates = resolve_git(program, path_var)?;
        let argv: Vec<CString> = std::iter::once(program.as_os_str())
            .chain(args.iter().copied())
            .map(c)
            .collect::<Result<_, _>>()?;
        let mut env = Vec::new();
        for (key, value) in build_clone_env(std::env::vars_os()) {
            let mut pair = key.into_vec();
            pair.push(b'=');
            pair.extend(value.into_vec());
            env.push(CString::new(pair).map_err(nul)?);
        }
        let pointers = |list: &[CString]| -> Vec<*mut libc::c_char> {
            list.iter()
                .map(|s| s.as_ptr().cast_mut())
                .chain([std::ptr::null_mut()])
                .collect()
        };
        let (argv_ptrs, env_ptrs) = (pointers(&argv), pointers(&env));
        // macOS has no pipe2: std makes the pipe and marks each end close-on-exec in later calls. Made under the
        // host's spawn lock, so no guarded spawn on another thread inherits the write end (our reader would then wait
        // for that unrelated child to exit) (fuck-powershell macos-nonatomic-cloexec-spawn-race).
        let (reader, writer) = goat2_engine_api::spawn_guard::create_locked(std::io::pipe)?;
        let spawn = |path: &CString, pid: &mut libc::pid_t| -> libc::c_int {
            #[cfg(target_os = "macos")]
            {
                // SAFETY: `path`, `argv_ptrs`, `env_ptrs`, `self.handle`, and `writer` outlive the call.
                unsafe {
                    spawn_with_posix_spawn(
                        path,
                        &argv_ptrs,
                        &env_ptrs,
                        self.handle.as_raw_fd(),
                        writer.as_raw_fd(),
                        libc::posix_spawn_file_actions_addfchdir_np,
                        pid,
                    )
                }
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                match resolve_addfchdir_np() {
                    Some(addfchdir) => {
                        // SAFETY: `path`, `argv_ptrs`, `env_ptrs`, `self.handle`, and `writer` outlive the call.
                        unsafe {
                            spawn_with_posix_spawn(
                                path,
                                &argv_ptrs,
                                &env_ptrs,
                                self.handle.as_raw_fd(),
                                writer.as_raw_fd(),
                                addfchdir,
                                pid,
                            )
                        }
                    }
                    None => {
                        // SAFETY: `path`, `argv_ptrs`, `env_ptrs`, `self.handle`, and `writer` outlive the call.
                        unsafe {
                            spawn_with_fork_fchdir(
                                path,
                                &argv_ptrs,
                                &env_ptrs,
                                self.handle.as_raw_fd(),
                                writer.as_raw_fd(),
                                pid,
                            )
                        }
                    }
                }
            }
        };
        // As execvp: a candidate that cannot be run (EACCES: not executable or a noexec mount; ENOEXEC;
        // gone meanwhile) passes the turn to the next one on PATH; when none runs, an EACCES seen on
        // the way wins, so a git that is there but not executable is not reported as missing.
        let mut refused = None;
        for candidate in &candidates {
            let mut pid: libc::pid_t = 0;
            let path = c(candidate.as_os_str())?;
            // Each attempt spawns under the spawn lock: git never inherits a descriptor another guarded site has made
            // but not yet marked close-on-exec, and the fork fallback's own pipe is made inside it.
            let rc = goat2_engine_api::spawn_guard::spawn_locked(|| spawn(&path, &mut pid));
            if rc == 0 {
                drop(writer);
                return Ok((GitChild(pid as u32), reader));
            }
            let passes = [
                libc::EACCES,
                libc::ENOEXEC,
                libc::ENOENT,
                libc::ENOTDIR,
                libc::ELOOP,
            ];
            if !passes.contains(&rc) {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            if refused != Some(libc::EACCES) {
                refused = Some(rc);
            }
        }
        Err(std::io::Error::from_raw_os_error(
            refused.unwrap_or(libc::ENOENT),
        ))
    }

    /// Start git inside this folder (see the Unix version; here by path, with no process group).
    #[cfg(not(unix))]
    pub(super) fn spawn_git(
        &self,
        program: &Path,
        args: &[&std::ffi::OsStr],
    ) -> std::io::Result<(GitChild, std::process::ChildStderr)> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut command = std::process::Command::new(program);
        command
            .no_console_window()
            .args(args)
            .current_dir(&self.path)
            .env_clear()
            .envs(build_clone_env(std::env::vars_os()))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())?;
        let Some(stderr) = child.stderr.take() else {
            // Piped above, so always there; without it git's progress and errors could not be read, so
            // git is stopped and reaped rather than left running unwatched.
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("git started without its stderr pipe"));
        };
        Ok((child, stderr))
    }
}

/// The absolute path posix_spawn runs for `program`: a path with a slash taken from the host's cwd, a bare name
/// searched in `path_var` (the host's PATH) as posix_spawnp would, with relative or empty entries taken from the
/// host's cwd too, since the spawn changes directory before it runs the program.
#[cfg(unix)]
pub(super) fn resolve_git(
    program: &Path,
    path_var: Option<std::ffi::OsString>,
) -> std::io::Result<Vec<PathBuf>> {
    if program.components().count() > 1 || program.is_absolute() {
        return Ok(vec![std::path::absolute(program)?]);
    }
    // With PATH unset, execvp searches confstr(_CS_PATH): /bin:/usr/bin (glibc), /usr/bin:/bin (macOS).
    let default = if cfg!(target_os = "macos") {
        "/usr/bin:/bin"
    } else {
        "/bin:/usr/bin"
    };
    let found =
        goat2_engine_api::path_env::executable_folders(&path_var.unwrap_or_else(|| default.into()))
            .filter_map(|dir| std::path::absolute(dir.join(program)).ok())
            .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.is_file()))
            .collect::<Vec<_>>();
    if found.is_empty() {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    }
    Ok(found)
}

#[cfg(unix)]
type AddFchdirFn =
    unsafe extern "C" fn(*mut libc::posix_spawn_file_actions_t, libc::c_int) -> libc::c_int;

#[cfg(all(unix, not(target_os = "macos")))]
fn resolve_addfchdir_np() -> Option<AddFchdirFn> {
    static SYM: std::sync::OnceLock<Option<AddFchdirFn>> = std::sync::OnceLock::new();
    *SYM.get_or_init(|| {
        // SAFETY: `RTLD_DEFAULT` and a static NUL-terminated symbol name are valid inputs to
        // `dlsym`. A non-null pointer has the standard `posix_spawn_file_actions_addfchdir_np`
        // signature (`int (*)(posix_spawn_file_actions_t *, int)`).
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

#[cfg(unix)]
unsafe fn spawn_with_posix_spawn(
    path: &std::ffi::CString,
    argv_ptrs: &[*mut libc::c_char],
    env_ptrs: &[*mut libc::c_char],
    dir_fd: libc::c_int,
    stderr_fd: libc::c_int,
    addfchdir: AddFchdirFn,
    pid: &mut libc::pid_t,
) -> libc::c_int {
    // SAFETY: the actions and attributes are initialized before use and destroyed after; every pointer handed to
    // posix_spawn (paths, argv, envp and their NUL-terminated arrays) outlives the call; the folder handle and the
    // pipe's write end are open until it returns. The child gets SIGPIPE back at its default, as std gives it.
    unsafe {
        let mut actions: libc::posix_spawn_file_actions_t = std::mem::zeroed();
        let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
        let mut defaults: libc::sigset_t = std::mem::zeroed();
        let mut rc = libc::posix_spawn_file_actions_init(&mut actions);
        if rc == 0 {
            rc = libc::posix_spawnattr_init(&mut attr);
            if rc == 0 {
                libc::sigemptyset(&mut defaults);
                libc::sigaddset(&mut defaults, libc::SIGPIPE);
                #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
                let mut flags = libc::POSIX_SPAWN_SETPGROUP | libc::POSIX_SPAWN_SETSIGDEF;
                // macOS: git inherits only what the file actions set up (stdin, stdout, stderr), never a descriptor
                // another thread made with pipe()/socketpair() and has not marked close-on-exec yet; the actions
                // themselves (dup2 of the stderr pipe, fchdir to the pinned folder) still run first
                // (fuck-powershell macos-nonatomic-cloexec-spawn-race).
                #[cfg(target_os = "macos")]
                {
                    flags |= libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
                }
                let flags = flags as _;
                rc = [
                    libc::posix_spawn_file_actions_addopen(
                        &mut actions,
                        0,
                        c"/dev/null".as_ptr(),
                        libc::O_RDONLY,
                        0,
                    ),
                    libc::posix_spawn_file_actions_addopen(
                        &mut actions,
                        1,
                        c"/dev/null".as_ptr(),
                        libc::O_WRONLY,
                        0,
                    ),
                    libc::posix_spawn_file_actions_adddup2(&mut actions, stderr_fd, 2),
                    addfchdir(&mut actions, dir_fd),
                    libc::posix_spawnattr_setpgroup(&mut attr, 0),
                    libc::posix_spawnattr_setsigdefault(&mut attr, &defaults),
                    libc::posix_spawnattr_setflags(&mut attr, flags),
                ]
                .into_iter()
                .find(|&step| step != 0)
                .unwrap_or_else(|| {
                    libc::posix_spawn(
                        pid,
                        path.as_ptr(),
                        &actions,
                        &attr,
                        argv_ptrs.as_ptr(),
                        env_ptrs.as_ptr(),
                    )
                });
                libc::posix_spawnattr_destroy(&mut attr);
            }
            libc::posix_spawn_file_actions_destroy(&mut actions);
        }
        rc
    }
}

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
fn last_raw_errno() -> libc::c_int {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
unsafe fn close_no_eintr(fd: libc::c_int) {
    // Do not retry close on EINTR: POSIX leaves fd state unspecified and Linux closes it.
    unsafe {
        libc::close(fd);
    }
}

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
unsafe fn write_errno_and_exit(pipe_w: libc::c_int, err: libc::c_int) -> ! {
    let bytes = err.to_ne_bytes();
    let mut written = 0usize;
    while written < bytes.len() {
        // SAFETY: `bytes[written..]` is a valid stack slice and `pipe_w` is an open pipe fd.
        let rc = unsafe {
            libc::write(
                pipe_w,
                bytes[written..].as_ptr().cast::<libc::c_void>(),
                bytes.len() - written,
            )
        };
        if rc > 0 {
            written += rc as usize;
        } else if rc < 0 && last_raw_errno() == libc::EINTR {
            continue;
        } else {
            break;
        }
    }
    // SAFETY: `pipe_w` is owned by the failed child and `_exit(127)` terminates without stdio flush.
    unsafe {
        libc::close(pipe_w);
        libc::_exit(127);
    }
}

/// Async-signal-safe `fork` + `fchdir` + `execve` fallback for Unix targets where
/// `posix_spawn_file_actions_addfchdir_np` is unavailable at runtime (e.g. glibc < 2.29).
#[cfg(all(unix, any(not(target_os = "macos"), test)))]
pub(super) unsafe fn spawn_with_fork_fchdir(
    path: &std::ffi::CString,
    argv_ptrs: &[*mut libc::c_char],
    env_ptrs: &[*mut libc::c_char],
    dir_fd: libc::c_int,
    stderr_fd: libc::c_int,
    pid: &mut libc::pid_t,
) -> libc::c_int {
    let mut fds = [-1 as libc::c_int; 2];
    #[cfg(target_os = "linux")]
    let mut err = {
        // SAFETY: `fds` points to a valid 2-element stack array.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return last_raw_errno();
        }
        0
    };
    #[cfg(not(target_os = "linux"))]
    let mut err = {
        // SAFETY: `fds` points to a valid 2-element stack array.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return last_raw_errno();
        }
        let set_cloexec = |fd: libc::c_int| -> libc::c_int {
            // SAFETY: `fd` is an open pipe descriptor owned by this call.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
                last_raw_errno()
            } else {
                0
            }
        };
        let r_err = set_cloexec(fds[0]);
        if r_err == 0 {
            set_cloexec(fds[1])
        } else {
            r_err
        }
    };
    let (pipe_r, mut pipe_w) = (fds[0], fds[1]);
    if err == 0 && pipe_w <= 2 {
        // SAFETY: `pipe_w` is open; `F_DUPFD_CLOEXEC` duplicates it to >= 3 so 0/1/2 dup2 cannot clobber it.
        let moved = unsafe { libc::fcntl(pipe_w, libc::F_DUPFD_CLOEXEC, 3) };
        if moved < 0 {
            err = last_raw_errno();
        } else {
            // SAFETY: `pipe_w` was replaced by `moved`.
            unsafe { close_no_eintr(pipe_w) };
            pipe_w = moved;
        }
    }
    if err != 0 {
        // SAFETY: both pipe descriptors are owned by this call and not yet shared.
        unsafe {
            close_no_eintr(pipe_r);
            close_no_eintr(pipe_w);
        }
        return err;
    }

    // SAFETY: between `fork()` and `execve()`/`_exit(127)`, the child calls only async-signal-safe
    // POSIX functions using pre-allocated C strings and pointer arrays that outlive the fork.
    let child_pid = unsafe { libc::fork() };
    if child_pid < 0 {
        let err = last_raw_errno();
        // SAFETY: fork failed, so only the parent owns `pipe_r` and `pipe_w`.
        unsafe {
            close_no_eintr(pipe_r);
            close_no_eintr(pipe_w);
        }
        return err;
    }
    if child_pid == 0 {
        // SAFETY: child owns its copies of `pipe_r`, `pipe_w`, `dir_fd`, `stderr_fd`, and pointer arrays.
        unsafe {
            close_no_eintr(pipe_r);
            if libc::setpgid(0, 0) != 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            if libc::fchdir(dir_fd) != 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            if stderr_fd != 2 {
                while libc::dup2(stderr_fd, 2) < 0 {
                    let e = last_raw_errno();
                    if e != libc::EINTR {
                        write_errno_and_exit(pipe_w, e);
                    }
                }
            } else if libc::fcntl(2, libc::F_SETFD, 0) < 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            let mut devnull_in = loop {
                let fd = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
                if fd >= 0 {
                    break fd;
                }
                let e = last_raw_errno();
                if e != libc::EINTR {
                    write_errno_and_exit(pipe_w, e);
                }
            };
            if devnull_in != 0 {
                while libc::dup2(devnull_in, 0) < 0 {
                    let e = last_raw_errno();
                    if e != libc::EINTR {
                        write_errno_and_exit(pipe_w, e);
                    }
                }
                close_no_eintr(devnull_in);
                devnull_in = 0;
            }
            let _ = devnull_in;
            let mut devnull_out = loop {
                let fd = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
                if fd >= 0 {
                    break fd;
                }
                let e = last_raw_errno();
                if e != libc::EINTR {
                    write_errno_and_exit(pipe_w, e);
                }
            };
            if devnull_out != 1 {
                while libc::dup2(devnull_out, 1) < 0 {
                    let e = last_raw_errno();
                    if e != libc::EINTR {
                        write_errno_and_exit(pipe_w, e);
                    }
                }
                close_no_eintr(devnull_out);
                devnull_out = 1;
            }
            let _ = devnull_out;
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = libc::SIG_DFL;
            libc::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = 0;
            if libc::sigaction(libc::SIGPIPE, &sa, std::ptr::null_mut()) != 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            libc::execve(
                path.as_ptr(),
                argv_ptrs.as_ptr().cast::<*const libc::c_char>(),
                env_ptrs.as_ptr().cast::<*const libc::c_char>(),
            );
            write_errno_and_exit(pipe_w, last_raw_errno());
        }
    }

    // SAFETY: parent closes write end so `read` receives EOF when child's `execve` closes `pipe_w`.
    unsafe { close_no_eintr(pipe_w) };
    let mut err_buf = [0u8; std::mem::size_of::<libc::c_int>()];
    let mut total_read = 0usize;
    while total_read < err_buf.len() {
        // SAFETY: `err_buf[total_read..]` is a valid stack slice.
        let rc = unsafe {
            libc::read(
                pipe_r,
                err_buf[total_read..].as_mut_ptr().cast::<libc::c_void>(),
                err_buf.len() - total_read,
            )
        };
        if rc == 0 {
            break;
        } else if rc > 0 {
            total_read += rc as usize;
        } else if last_raw_errno() != libc::EINTR {
            total_read = usize::MAX;
            break;
        }
    }
    // SAFETY: done reading from `pipe_r`.
    unsafe { close_no_eintr(pipe_r) };

    if total_read == 0 {
        *pid = child_pid;
        return 0;
    }

    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: child failed before/at `execve` and exited; reap it so no zombie remains.
        let waited = unsafe { libc::waitpid(child_pid, &mut status, 0) };
        if waited >= 0 || last_raw_errno() != libc::EINTR {
            break;
        }
    }

    if total_read == err_buf.len() {
        libc::c_int::from_ne_bytes(err_buf)
    } else {
        libc::EIO
    }
}

/// git started by [PinnedFolder::spawn_git]: on Unix only its pid, which is also its group id. Nothing reaps it but
/// [settle_git].
#[cfg(unix)]
pub(super) struct GitChild(pub(super) u32);

#[cfg(unix)]
impl GitChild {
    pub(super) fn id(&self) -> u32 {
        self.0
    }
}

#[cfg(not(unix))]
pub(super) type GitChild = std::process::Child;
