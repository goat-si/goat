//! Local relay for a TUI's environment. hc 0.1.22 persists `terminal.run.env` in its registry,
//! even for a terminal with `keep=false`. Pass only the one-use socket path in hc's environment.

pub const LAUNCH_FLAG: &str = "--terminal-tui";
#[cfg(unix)]
pub(crate) const LAUNCH_SOCKET: &str = "GOAT2_TERMINAL_LAUNCH_SOCKET";

#[cfg(unix)]
mod unix {
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};
    use std::io::{self, Read};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use tokio::io::AsyncWriteExt;

    use super::LAUNCH_SOCKET;

    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
    const RELAY_PREFIX: &str = "g2-tui-";
    /// A relay directory lives at most one handshake; older ones were left by a host that died
    /// mid hand-off.
    const STALE_AFTER: Duration = Duration::from_secs(60);

    pub(super) type Environment = BTreeMap<OsString, OsString>;

    pub(crate) struct Relay {
        dir: PathBuf,
        pub socket: PathBuf,
        listener: tokio::net::UnixListener,
    }

    impl Relay {
        pub fn bind() -> io::Result<Self> {
            // Unix sockets have short path limits. A private directory protects the socket even
            // on a shared /tmp and a new random path is used for every launch.
            let dir = Path::new("/tmp").join(format!("{RELAY_PREFIX}{}", uuid::Uuid::new_v4()));
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            let socket = dir.join("s");
            match tokio::net::UnixListener::bind(&socket) {
                Ok(listener) => Ok(Self {
                    dir,
                    socket,
                    listener,
                }),
                Err(e) => {
                    let _ = std::fs::remove_dir(&dir);
                    Err(e)
                }
            }
        }

        pub async fn send(&self, env: Environment) -> io::Result<()> {
            tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
                let (mut stream, _) = self.listener.accept().await?;
                // Unlink before sending so a second process cannot connect or read the data.
                std::fs::remove_file(&self.socket)?;
                stream
                    .write_all(&serde_json::to_vec(&env.into_iter().collect::<Vec<_>>())?)
                    .await?;
                stream.shutdown().await
            })
            .await?
        }
    }

    impl Drop for Relay {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket);
            let _ = std::fs::remove_dir(&self.dir);
        }
    }

    /// Remove this user's relay directories that outlived any hand-off (the host died in one).
    pub(crate) fn sweep_stale_relays() {
        sweep_relays_in(Path::new("/tmp"), STALE_AFTER);
    }

    pub(crate) fn sweep_relays_in(root: &Path, older_than: Duration) {
        use std::os::unix::fs::MetadataExt;
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        // SAFETY: getuid has no preconditions and touches no memory.
        let uid = unsafe { libc::getuid() };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_prefix(RELAY_PREFIX)) else {
                continue;
            };
            if uuid::Uuid::try_parse(id).is_err() {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let stale = meta
                .modified()
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age >= older_than);
            if meta.is_dir() && meta.uid() == uid && stale {
                let _ = std::fs::remove_file(path.join("s"));
                let _ = std::fs::remove_dir(&path);
            }
        }
    }

    fn terminal_variable(name: &OsStr) -> bool {
        name.as_encoded_bytes().starts_with(b"HC_")
            || matches!(
                name.to_str(),
                Some("TERM" | "COLORTERM" | "TERM_PROGRAM" | "TERM_PROGRAM_VERSION" | "PWD")
            )
    }

    pub fn exec(mut argv: impl Iterator<Item = OsString>) -> io::Error {
        let result = (|| -> io::Result<io::Error> {
            let program = argv.next().ok_or(io::Error::other("missing CLI"))?;
            let path =
                std::env::var_os(LAUNCH_SOCKET).ok_or(io::Error::other("missing launch socket"))?;
            let mut stream = std::os::unix::net::UnixStream::connect(path)?;
            stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes)?;
            let env: Vec<(OsString, OsString)> = serde_json::from_slice(&bytes)?;
            drop(bytes);
            Ok(std::process::Command::new(program)
                .args(argv)
                .env_clear()
                .envs(env)
                .envs(std::env::vars_os().filter(|(name, _)| terminal_variable(name)))
                .exec())
        })();
        match result {
            Ok(err) | Err(err) => err,
        }
    }
}

#[cfg(unix)]
pub(crate) use unix::Relay;
#[cfg(unix)]
pub use unix::exec;
#[cfg(all(unix, test))]
pub(crate) use unix::sweep_relays_in;
#[cfg(unix)]
pub(crate) use unix::sweep_stale_relays;
