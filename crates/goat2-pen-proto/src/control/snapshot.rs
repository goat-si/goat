//! `watch.snapshot` sends the full member list per change (pen/internal/daemon/snapshot.go).
//! Each `json.Marshal` line ends with LF. Only Rust writes `"impl":"rust"` first.

use super::reply::{IMPL_RUST, NameRef};
use serde::Serialize;

/// maxSnapWatchers: watch.snapshot connections at once (snapshot.go:53).
pub const MAX_SNAP_WATCHERS: usize = 8;
/// A watcher this many lines behind is closed (snapshot.go:80-92).
pub const SNAP_WATCHER_BACKLOG: usize = 16;
/// The refusal past [MAX_SNAP_WATCHERS] (snapshot.go:101).
pub const TOO_MANY_SNAPSHOT_WATCHERS: &str = "too many snapshot watchers";

/// SnapshotRelay (snapshot.go:31-37): a relay and its uplink's state. source is absent for a configured relay.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SnapshotRelay {
    pub url: String,
    /// connecting, up or replaced.
    pub uplink: String,
    /// "learned" or "fallback" for a relay recovery added.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

/// SnapshotMember (snapshot.go:39-48); user and hostKeys are always present.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SnapshotMember {
    #[serde(rename = "nodeId")]
    pub node_id: String,
    #[serde(rename = "signPub")]
    pub sign_pub: String,
    #[serde(rename = "noisePub")]
    pub noise_pub: String,
    pub name: String,
    /// Login user.
    pub user: String,
    /// sshd host keys (Go copies them into a made slice: never null).
    #[serde(rename = "hostKeys")]
    pub host_keys: Vec<String>,
    /// This node, or a peer whose last session left it online.
    pub online: bool,
}

/// [Snapshot::line] adds `t`. Empty members, revoked and relays encode as `[]` (snapshot.go:10-29).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Snapshot {
    /// Generation, raised once per published change.
    #[serde(rename = "gen")]
    pub generation: u64,
    pub mesh: String,
    #[serde(rename = "self")]
    pub self_id: String,
    /// Members, sorted.
    pub members: Vec<SnapshotMember>,
    /// Revoked, sorted.
    pub revoked: Vec<NameRef>,
    /// Relays: the configured ones first.
    pub relays: Vec<SnapshotRelay>,
    /// Direct listener: "off", "failed" or its address.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub direct: String,
    #[serde(rename = "directError", skip_serializing_if = "String::is_empty")]
    pub direct_error: String,
    #[serde(rename = "directErrorCode", skip_serializing_if = "String::is_empty")]
    pub direct_error_code: String,
    /// Mode in force: off, tailnet or lan.
    #[serde(rename = "directMode", skip_serializing_if = "String::is_empty")]
    pub direct_mode: String,
    /// "off" or "lan", absent while undecided.
    #[serde(rename = "lanAdvice", skip_serializing_if = "String::is_empty")]
    pub lan_advice: String,
}

impl Snapshot {
    /// `snapshotLineLocked` (snapshot.go:56-71). Set `rust_impl` on every Rust frame.
    pub fn line(&self, rust_impl: bool) -> Vec<u8> {
        #[derive(Serialize)]
        struct Frame<'a> {
            #[serde(rename = "impl", skip_serializing_if = "Option::is_none")]
            implementation: Option<&'static str>,
            t: &'static str,
            #[serde(flatten)]
            snapshot: &'a Snapshot,
        }
        super::goencode::json_line(&Frame {
            implementation: rust_impl.then_some(IMPL_RUST),
            t: "snapshot",
            snapshot: self,
        })
    }
}
