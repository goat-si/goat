//! Where this machine's Pen 2 node keeps its state. Ported from v1
//! `packages/pen-protocol/src/snapshot.ts:76-96` (penStateDir, penLeftMesh) @ 916b5ccc1b2 with Pen 2's
//! folders and channel record (pen/internal/state/names.go, state.go).

use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use sha2::{Digest as _, Sha256};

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

    /// The variable that names the folder of the node's ssh config and known_hosts.
    pub fn ssh_dir_env(self) -> &'static str {
        match self {
            PenChannel::Release => "GOAT2_PEN_SSH_DIR",
            PenChannel::Dev => "GOAT2_DEV_PEN_SSH_DIR",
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

    /// Reads `<dir>/mesh.json` and returns the 26-character Pen `nodeId` of the mesh's founder
    /// (the Pen Hub that created `expected_mesh_id`), cryptographically verified against
    /// `expected_mesh_id = base32(SHA-256(found_body)[0..16])` and `nodeId = base32(SHA-256(signPub)[0..16])`.
    /// Returns `None` if `mesh.json` is absent, unreadable, or does not hold the verified `found`
    /// record for `expected_mesh_id`.
    pub fn founder_node_id(&self, expected_mesh_id: &str) -> Option<String> {
        let raw = std::fs::read_to_string(self.dir.join("mesh.json")).ok()?;
        parse_founder_node_id_from_mesh_json(&raw, expected_mesh_id)
    }
}

/// Parses a Pen 2 `mesh.json` payload and returns the verified 26-character Pen `nodeId` of the
/// mesh founder (Pen Hub) for `expected_mesh_id`.
///
/// Every member of a Pen mesh holds the same `found` record; `expected_mesh_id` is verified as
/// `base32_lower(SHA-256(found_body)[0..16])` and the founder's `nodeId` is verified as
/// `base32_lower(SHA-256(signPub)[0..16])` matching both the record's `by` and embedded card.
pub fn parse_founder_node_id_from_mesh_json(raw: &str, expected_mesh_id: &str) -> Option<String> {
    if !is_pen_id(expected_mesh_id) {
        return None;
    }
    let root: serde_json::Value = serde_json::from_str(raw).ok()?;
    let records = root.get("records")?.as_array()?;
    if records.len() > 4096 {
        return None;
    }
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    for rec in records {
        let Some(body_b64) = rec.get("body").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Ok(body_bytes) = b64.decode(body_b64) else {
            continue;
        };
        if body_bytes.len() > 2048 {
            continue;
        }
        let body_digest = Sha256::digest(&body_bytes);
        let mut mesh_prefix = [0u8; 16];
        mesh_prefix.copy_from_slice(&body_digest[..16]);
        if encode_base32_lower_16(&mesh_prefix) != expected_mesh_id {
            continue;
        }
        let Ok(body_val) = serde_json::from_slice::<serde_json::Value>(&body_bytes) else {
            continue;
        };
        if body_val.get("type").and_then(serde_json::Value::as_str) != Some("found")
            || body_val.get("mesh").and_then(serde_json::Value::as_str) != Some("-")
        {
            continue;
        }
        let Some(by) = body_val.get("by").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Ok(sign_pub) = b64.decode(by) else {
            continue;
        };
        if sign_pub.len() != 32 {
            continue;
        }
        let Some(card_b64) = body_val
            .get("card")
            .and_then(|c| c.get("body"))
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let Ok(card_bytes) = b64.decode(card_b64) else {
            continue;
        };
        if card_bytes.len() > 2048 {
            continue;
        }
        let Ok(card_val) = serde_json::from_slice::<serde_json::Value>(&card_bytes) else {
            continue;
        };
        if card_val.get("mesh").and_then(serde_json::Value::as_str) != Some("-")
            || card_val.get("inviter").and_then(serde_json::Value::as_str) != Some("-")
            || card_val.get("signPub").and_then(serde_json::Value::as_str) != Some(by)
        {
            continue;
        }
        let Some(node_id) = card_val.get("nodeId").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let pub_digest = Sha256::digest(&sign_pub);
        let mut node_prefix = [0u8; 16];
        node_prefix.copy_from_slice(&pub_digest[..16]);
        let derived = encode_base32_lower_16(&node_prefix);
        if node_id == derived && is_pen_id(node_id) {
            return Some(derived);
        }
    }
    None
}

fn is_pen_id(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// RFC 4648 lowercase base32 without padding over 16 bytes -> 26 characters (matches Pen's
/// `ident.NodeID` and `mesh.MeshID`).
fn encode_base32_lower_16(bytes: &[u8; 16]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(26);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in bytes {
        buf = (buf << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buf >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buf << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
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

    #[test]
    fn founder_node_id_verifies_against_pen_protocol_vector_and_rejects_mismatch() {
        let vector_raw = include_str!("../../../../pen/protocol/vectors/mesh.json");
        let vector: serde_json::Value = serde_json::from_str(vector_raw).unwrap();
        let mesh_id = vector["meshId"].as_str().unwrap();
        let founder_id = vector["identities"][0]["nodeId"].as_str().unwrap();
        let records = &vector["view"]["arrival"];
        let mesh_json = serde_json::json!({
            "meshId": mesh_id,
            "records": records,
        })
        .to_string();

        // Matches official Pen protocol vector cryptographically.
        assert_eq!(
            parse_founder_node_id_from_mesh_json(&mesh_json, mesh_id).as_deref(),
            Some(founder_id)
        );
        // Wrong mesh id -> refused.
        assert_eq!(
            parse_founder_node_id_from_mesh_json(&mesh_json, "aaaaaaaaaaaaaaaaaaaaaaaaaa"),
            None
        );
        // Invalid mesh id format -> refused.
        assert_eq!(
            parse_founder_node_id_from_mesh_json(&mesh_json, "not-a-valid-pen-id"),
            None
        );

        // Disk read via PenNode::founder_node_id works and returns None when absent.
        let dir = tempfile::tempdir().unwrap();
        let node = PenNode {
            dir: dir.path().to_path_buf(),
            channel: PenChannel::Dev,
        };
        assert_eq!(node.founder_node_id(mesh_id), None);
        std::fs::write(dir.path().join("mesh.json"), &mesh_json).unwrap();
        assert_eq!(node.founder_node_id(mesh_id).as_deref(), Some(founder_id));
    }
}
