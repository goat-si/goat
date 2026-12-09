//! Where this machine's Pen 2 node keeps its state. Ported from v1
//! `packages/pen-protocol/src/snapshot.ts:76-96` (penStateDir, penLeftMesh) @ 916b5ccc1b2 with Pen 2's
//! folders and channel record (pen/internal/state/names.go, state.go).

use std::path::{Component, Path, PathBuf};

/// Which Pen 2 node a host talks to: the release node or the GOAT 2 (Dev) node (owner 2026-11-29).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PenChannel {
    Release,
    Dev,
}

impl PenChannel {
    /// The variable that moves the node's folder (pen/internal/state/names.go HomeEnv).
    pub fn home_env(self) -> &'static str {
        match self {
            PenChannel::Release => "GOAT2_PEN_HOME",
            PenChannel::Dev => "GOAT2_DEV_PEN_HOME",
        }
    }

    /// The variable that sets the direct listener (CONTRACT "Direct listener": "lan", "off" or an address).
    pub fn direct_env(self) -> &'static str {
        match self {
            PenChannel::Release => "GOAT2_PEN_DIRECT",
            PenChannel::Dev => "GOAT2_DEV_PEN_DIRECT",
        }
    }

    /// The variable that makes `goat2-pen up` give a node with no relay this build's relays (its `--default-relays`).
    /// A variable, so a goat2-pen from before it (one found on PATH) starts as before instead of refusing a flag.
    pub fn default_relays_env(self) -> &'static str {
        match self {
            PenChannel::Release => "GOAT2_PEN_DEFAULT_RELAYS",
            PenChannel::Dev => "GOAT2_DEV_PEN_DEFAULT_RELAYS",
        }
    }

    /// What the folder's `channel` file holds (state.go channelName).
    fn record(self) -> &'static str {
        match self {
            PenChannel::Release => "release",
            PenChannel::Dev => "dev",
        }
    }

    /// The protocol tag every domain-separation string starts with (pen/internal/state/names.go Proto):
    /// a Dev node proves no delivery to a release program and the other way round.
    pub fn proto(self) -> &'static str {
        match self {
            PenChannel::Release => "goat2-pen",
            PenChannel::Dev => "goat2-dev-pen",
        }
    }
}

/// One Pen 2 node on this machine: its state folder and the channel it must belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PenNode {
    pub dir: PathBuf,
    pub channel: PenChannel,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NodeError {
    #[error("{0} holds no Pen 2 node of this channel yet (no channel record)")]
    NoRecord(String),
    #[error("{dir} belongs to the {found} Pen 2 node, not the {want} one")]
    OtherChannel {
        dir: String,
        found: String,
        want: String,
    },
    #[error("reading {0}: {1}")]
    Read(String, String),
}

impl PenNode {
    /// The folder the Go node of `channel` uses: `$GOAT2_PEN_HOME` / `$GOAT2_DEV_PEN_HOME` when set (a
    /// relative one against `cwd`, as Go's filepath.Abs does), else `~/.goat2/pen` or `~/.goat2-dev/pen`.
    pub fn locate(env_home: Option<&str>, home: &Path, cwd: &Path, channel: PenChannel) -> PenNode {
        let dir = match env_home.filter(|s| !s.is_empty()) {
            Some(p) => clean(&cwd.join(p)), // join keeps an absolute p as it is
            None => home
                .join(match channel {
                    PenChannel::Release => ".goat2",
                    PenChannel::Dev => ".goat2-dev",
                })
                .join("pen"),
        };
        PenNode { dir, channel }
    }

    /// The node's owner-only control socket (pen/internal/daemon/control.go SocketPath).
    pub fn socket_path(&self) -> PathBuf {
        self.dir.join("control.sock")
    }

    /// Pen's `left` marker: this machine left its mesh (a departure, unlike a dead watch).
    pub fn left_mesh(&self) -> bool {
        self.dir.join("left").exists()
    }

    /// The folder belongs to this channel's node: its `channel` record (written by the Go node when it
    /// first opens the folder) names this channel. Checked before every connection, so a Dev client never
    /// talks to the release node through a folder it was pointed at, nor the other way round.
    pub fn check_channel(&self) -> Result<(), NodeError> {
        let path = self.dir.join("channel");
        match std::fs::read_to_string(&path) {
            Ok(s) if s.trim() == self.channel.record() => Ok(()),
            Ok(s) => Err(NodeError::OtherChannel {
                dir: self.dir.display().to_string(),
                found: s.trim().to_owned(),
                want: self.channel.record().to_owned(),
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(NodeError::NoRecord(self.dir.display().to_string()))
            }
            Err(e) => Err(NodeError::Read(path.display().to_string(), e.to_string())),
        }
    }
}

/// Go's filepath.Clean (which filepath.Abs applies): "." dropped, ".." removes the part before it
/// without asking the file system, never above the root (review of 255739cc871, finding 1).
fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                match out.components().next_back() {
                    Some(Component::Normal(_)) => {
                        out.pop();
                    }
                    // "/.." is "/" (also a Windows drive root)
                    Some(Component::RootDir) | Some(Component::Prefix(_)) => {}
                    // a relative path that climbs past its start keeps the ".."
                    _ => out.push(".."),
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_channel_finds_its_folder_and_a_relative_override_resolves_like_go() {
        let (home, cwd) = (Path::new("/home/u"), Path::new("/work"));
        let at = |env: Option<&str>, ch| PenNode::locate(env, home, cwd, ch).dir;
        assert_eq!(
            at(None, PenChannel::Release),
            PathBuf::from("/home/u/.goat2/pen")
        );
        assert_eq!(
            at(None, PenChannel::Dev),
            PathBuf::from("/home/u/.goat2-dev/pen")
        );
        assert_eq!(
            at(Some(""), PenChannel::Dev),
            PathBuf::from("/home/u/.goat2-dev/pen")
        );
        assert_eq!(at(Some("/x/p"), PenChannel::Release), PathBuf::from("/x/p"));
        // Review of 71fbc5a9a84, finding 2: Go resolves a relative override against its working directory.
        assert_eq!(at(Some("d"), PenChannel::Dev), PathBuf::from("/work/d"));
        // Review of 255739cc871, finding 1: "." and ".." are cleaned like Go's filepath.Abs, without the
        // file system (absent/.. resolves although "absent" does not exist).
        assert_eq!(
            at(Some("absent/../relative-pen"), PenChannel::Dev),
            PathBuf::from("/work/relative-pen")
        );
        assert_eq!(
            at(Some("./a/./b/.."), PenChannel::Dev),
            PathBuf::from("/work/a")
        );
        assert_eq!(at(Some("/x/../../y"), PenChannel::Dev), PathBuf::from("/y"));
        assert_eq!(
            at(Some("../../../../up"), PenChannel::Dev),
            PathBuf::from("/up")
        );
        let n = PenNode::locate(Some("/x/p"), home, cwd, PenChannel::Release);
        assert_eq!(n.socket_path(), PathBuf::from("/x/p/control.sock"));
        assert_eq!(PenChannel::Dev.home_env(), "GOAT2_DEV_PEN_HOME");
    }

    // Review of 71fbc5a9a84, finding 1: a folder of the other channel, or one no node of this channel
    // opened, is refused before any connection.
    #[test]
    fn a_folder_of_the_other_channel_or_without_a_record_is_refused() {
        let dir = std::env::temp_dir().join(format!(
            "goat2-mesh-home-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dev = PenNode {
            dir: dir.clone(),
            channel: PenChannel::Dev,
        };
        assert!(matches!(dev.check_channel(), Err(NodeError::NoRecord(_))));
        std::fs::write(dir.join("channel"), "release\n").unwrap();
        assert!(matches!(
            dev.check_channel(),
            Err(NodeError::OtherChannel { .. })
        ));
        let release = PenNode {
            dir: dir.clone(),
            channel: PenChannel::Release,
        };
        assert_eq!(release.check_channel(), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
