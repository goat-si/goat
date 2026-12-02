//! Local relay for a TUI's arguments and environment. hc 0.1.22 persists `terminal.run`'s argv
//! and env in its registry, even for a terminal with `keep=false`, and lists the argv to every
//! client. A CLI argument can hold a credential (Claude's merged `--settings` JSON, a Codex `-c`
//! override), so hc gets only `goat2-host --terminal-tui <program>` and, in its environment, the
//! one-use socket path; the arguments and environment come through the socket.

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

    /// What the socket carries: the CLI's arguments after its program, its environment, and the host's
    /// own inspector decision. The launcher runs under whichever hc started it, so it never reads that
    /// decision from its own environment; a payload without it (an older host) means no inspector.
    #[derive(serde::Serialize, serde::Deserialize)]
    pub(crate) struct Payload {
        pub args: Vec<OsString>,
        pub env: Vec<(OsString, OsString)>,
        #[serde(default)]
        pub keep_inspector: bool,
    }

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

        pub async fn send(&self, args: Vec<OsString>, env: Environment) -> io::Result<()> {
            let payload = Payload {
                args,
                env: env.into_iter().collect(),
                keep_inspector: goat2_engine_api::node_inspector::inspector_allowed(),
            };
            tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
                let (mut stream, _) = self.listener.accept().await?;
                // Unlink before sending so a second process cannot connect or read the data.
                std::fs::remove_file(&self.socket)?;
                stream.write_all(&serde_json::to_vec(&payload)?).await?;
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

    /// The CLI's command from the relay payload and the terminal's own variables. No Node inspector
    /// in its argv or environment unless the host that sent the payload allowed one
    /// (goat2_engine_api::node_inspector); nothing here reads this process's environment.
    pub(crate) fn cli_command(
        program: &OsStr,
        payload: Payload,
        terminal: impl Iterator<Item = (OsString, OsString)>,
    ) -> std::process::Command {
        use goat2_engine_api::node_inspector as inspector;
        let Payload {
            args,
            env,
            keep_inspector,
        } = payload;
        let (args, _) = inspector::strip_inspector_args_decided(
            program,
            &args,
            &env,
            false,
            None,
            keep_inspector,
        );
        let mut command = std::process::Command::new(program);
        command.args(args).env_clear().envs(env).envs(terminal);
        inspector::remove_inspector_node_options_decided(&mut command, false, keep_inspector);
        command
    }

    pub fn exec(mut argv: impl Iterator<Item = OsString>) -> io::Error {
        let result = (|| -> io::Result<io::Error> {
            let program = argv.next().ok_or(io::Error::other("missing CLI"))?;
            if argv.next().is_some() {
                return Err(io::Error::other(
                    "CLI arguments come only through the relay",
                ));
            }
            let path =
                std::env::var_os(LAUNCH_SOCKET).ok_or(io::Error::other("missing launch socket"))?;
            let mut stream = std::os::unix::net::UnixStream::connect(path)?;
            // macOS answers EINVAL to SO_RCVTIMEO once the relay has already written and closed;
            // the read below then returns at once, so the timeout is not needed in that case.
            if let Err(err) = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))
                && err.kind() != io::ErrorKind::InvalidInput
            {
                return Err(err);
            }
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes)?;
            let payload: Payload = serde_json::from_slice(&bytes)?;
            drop(bytes);
            let terminal = std::env::vars_os().filter(|(name, _)| terminal_variable(name));
            Ok(cli_command(&program, payload, terminal).exec())
        })();
        match result {
            Ok(err) | Err(err) => err,
        }
    }

    #[cfg(test)]
    mod inspector_tests {
        use super::*;

        fn payload(keep_inspector: bool) -> Payload {
            Payload {
                args: ["--no-warnings", "--inspect-brk=127.0.0.1:0", "-e", "1"]
                    .map(OsString::from)
                    .to_vec(),
                env: vec![
                    ("NODE_OPTIONS".into(), "--inspect".into()),
                    ("PATH".into(), "/usr/bin".into()),
                ],
                keep_inspector,
            }
        }

        /// The launcher runs under whichever hc started it: it follows the decision of the host that
        /// sent the payload, never its own environment (cli_command reads none).
        #[test]
        fn the_cli_command_follows_the_senders_decision() {
            let refused = cli_command(OsStr::new("node"), payload(false), std::iter::empty());
            assert_eq!(
                refused.get_args().collect::<Vec<_>>(),
                ["--no-warnings", "-e", "1"]
            );
            // env_clear: the child gets only what is set, and NODE_OPTIONS is no longer set.
            assert!(
                !refused
                    .get_envs()
                    .any(|(name, value)| name == "NODE_OPTIONS" && value.is_some())
            );
            assert!(refused.get_envs().any(|(name, _)| name == "PATH"));
            let kept = cli_command(OsStr::new("node"), payload(true), std::iter::empty());
            assert_eq!(kept.get_args().count(), 4);
            assert!(
                kept.get_envs().any(|(name, value)| name == "NODE_OPTIONS"
                    && value == Some(OsStr::new("--inspect")))
            );
        }

        #[test]
        fn a_payload_from_an_older_host_means_no_inspector() {
            let older: Payload = serde_json::from_str(r#"{"args":[],"env":[]}"#).unwrap();
            assert!(!older.keep_inspector);
        }
    }
}

#[cfg(all(unix, test))]
pub(crate) use unix::Payload;
#[cfg(unix)]
pub(crate) use unix::Relay;
#[cfg(unix)]
pub use unix::exec;
#[cfg(all(unix, test))]
pub(crate) use unix::sweep_relays_in;
#[cfg(unix)]
pub(crate) use unix::sweep_stale_relays;
