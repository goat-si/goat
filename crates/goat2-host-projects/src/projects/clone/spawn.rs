//! Starting git inside the pinned destination folder: a plain spawn, on Unix goat2_engine_api::pinned_spawn.

use std::path::{Path, PathBuf};

use super::{FolderId, build_clone_env};

/// The destination folder as opened under the claims lock. git is started inside this very folder (Unix: a
/// `posix_spawn` fchdir action on the handle) and clones into `.`, so no rename above it, before or after the spawn,
/// can point git at another folder than the one whose identity the claim pinned.
pub struct PinnedFolder {
    #[cfg(not(unix))]
    path: PathBuf,
    #[cfg(unix)]
    handle: std::fs::File,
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
    /// /dev/null and stderr piped back. Unix: in a new process group, through [goat2_engine_api::pinned_spawn].
    #[cfg(unix)]
    pub(super) fn spawn_git(
        &self,
        program: &Path,
        args: &[&std::ffi::OsStr],
    ) -> std::io::Result<(GitChild, std::io::PipeReader)> {
        use goat2_engine_api::pinned_spawn::PinnedCommand;
        use goat2_engine_api::spawn_guard::{create_locked, spawn_locked};
        use std::os::fd::AsFd;

        let environment = build_clone_env(std::env::vars_os());
        let command = PinnedCommand::new(
            program,
            std::env::var_os("PATH"),
            args.iter().copied(),
            environment,
        )?;
        // macOS has no pipe2: std makes the pipe and marks each end close-on-exec in later calls. Made under the
        // host's spawn lock, so no guarded spawn on another thread inherits the write end (our reader would then wait
        // for that unrelated child to exit) (fuck-powershell macos-nonatomic-cloexec-spawn-race).
        let (reader, writer) = create_locked(std::io::pipe)?;
        let pid = command.start(self.handle.as_fd(), None, writer.as_fd(), |call| {
            spawn_locked(|| {
                // SAFETY: the arguments of the call are valid until this closure returns.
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
        })?;
        Ok((GitChild(pid as u32), reader))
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
