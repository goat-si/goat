//! The `status` and `ls` answers and the compact status of the switch contract, in Go's shape.
//!
//! `status` carries `"impl":"rust"` as its first member (the default host's marker) and, only while the node is
//! failed closed, a Rust-only last member `failClosed` with the reason. `features` lists only what installed lanes
//! serve (D9), so it is absent while there is none. The compact status answers `{"op":"status","continue":true}` with
//! `impl`, `version`, `pid` and `features` (always an array) and stays under 4 KiB.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:594-698` (`Status`, `ownerStatus`,
//! `status`, `ls`, `refs`).

use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::reply::{
    CompactStatus, IMPL_RUST, LsMember, LsReply, LsRevoked, NameRef, OwnerStatus, Status,
};
use goat2_pen_proto::control::request::{Account, LoginKey};
use goat2_pen_proto::identity::fingerprint;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::mesh::view::Member;
use serde::ser::{Serialize, SerializeMap, Serializer};

use crate::runtime::Core;

/// The most bytes a compact status may take (switch contract).
pub const COMPACT_STATUS_MAX: usize = 4096;

/// `refs`: node id and name of each member.
pub fn refs(ms: &[Member]) -> Vec<NameRef> {
    ms.iter()
        .map(|m| NameRef {
            node_id: m.node_id.clone(),
            name: m.name.clone(),
        })
        .collect()
}

/// A view member serialized as Go's `mesh.Member` (field order and `omitempty` of `view.go:13-30`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemberJson(pub Member);

impl Serialize for MemberJson {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let m = &self.0;
        let mut map = s.serialize_map(None)?;
        map.serialize_entry("nodeId", &m.node_id)?;
        map.serialize_entry("signPub", &m.sign_pub)?;
        map.serialize_entry("noisePub", &m.noise_pub)?;
        map.serialize_entry("name", &m.name)?;
        if !m.admitted_by.is_empty() {
            map.serialize_entry("admittedBy", &m.admitted_by)?;
        }
        if let Some(k) = m.host_keys.as_deref().filter(|k| !k.is_empty()) {
            map.serialize_entry("hostKeys", k)?;
        }
        if !m.user.is_empty() {
            map.serialize_entry("user", &m.user)?;
        }
        if let Some(a) = m.addrs.as_deref().filter(|a| !a.is_empty()) {
            map.serialize_entry("addrs", a)?;
        }
        if m.addrs_n != 0 {
            map.serialize_entry("addrsN", &m.addrs_n)?;
        }
        map.serialize_entry("since", &m.since)?;
        if !m.via.is_empty() {
            map.serialize_entry("via", &m.via)?;
        }
        if !m.email.is_empty() {
            map.serialize_entry("email", &m.email)?;
        }
        map.end()
    }
}

/// The view's account binding as the control reply carries it.
pub fn account_of(a: &record::Account) -> Account {
    Account {
        login_url: a.login_url.clone(),
        login_key: LoginKey {
            kid: a.login_key.kid.clone(),
            public: a.login_key.pub_key.clone(),
        },
        sub: a.sub.clone(),
        account_id: a.account_id.clone(),
        provider: a.provider.clone(),
    }
}

/// `d.status()`: what `status`, `name`, `owner` and `reconnect` share (no `impl`, no status-only members).
pub fn base_status(core: &Core) -> Status {
    let v = core.view();
    let cfg = core.config();
    Status {
        implementation: None,
        node_id: core.keys().node_id.clone(),
        fingerprint: core.keys().fingerprint.clone(),
        name: v
            .members
            .get(&core.keys().sign_pub)
            .map(|m| m.name.clone())
            .unwrap_or_default(),
        relay: cfg.relay_list().first().cloned().unwrap_or_default(),
        relays: core.relays().states(&cfg.relay_list()),
        uplink: core.relays().uplink_state(),
        mesh_id: v.mesh_id.clone(),
        members: i64::try_from(v.members.len()).unwrap_or(i64::MAX),
        pid: core.pid(),
        ..Status::default()
    }
}

/// `ownerStatus`.
pub fn owner_status(core: &Core) -> Option<OwnerStatus> {
    core.view().owner.as_ref().map(|o| OwnerStatus {
        owner_name: o.owner_name.clone(),
        account_id: o.account_id.clone(),
        updated_at: o.updated_at,
    })
}

/// The `status` op's answer (Go's status case of `do`), with `impl` first.
pub fn status(core: &Core) -> Status {
    let mut s = base_status(core);
    let d = core.direct().get();
    s.implementation = Some(IMPL_RUST.to_owned());
    s.direct = d.state;
    s.direct_error = d.error;
    s.direct_error_code = d.error_code;
    s.direct_mode = d.mode;
    s.lan_advice = core.lan_advice();
    s.version = core.settings().version.clone();
    s.features = core.features();
    s.owner = owner_status(core);
    s.sessions = core
        .ports()
        .sessions
        .map(|p| p.meters())
        .unwrap_or_default();
    s
}

/// The `status` line; a failed-closed node adds `failClosed` last.
pub fn status_line(core: &Core) -> Vec<u8> {
    #[derive(serde::Serialize)]
    struct WithReason<'a> {
        #[serde(flatten)]
        status: &'a Status,
        #[serde(rename = "failClosed", skip_serializing_if = "Option::is_none")]
        fail_closed: Option<String>,
    }
    encoder_line(&WithReason {
        status: &status(core),
        fail_closed: core.fail_closed(),
    })
}

/// The compact status line of the switch contract.
pub fn compact_line(core: &Core) -> Vec<u8> {
    encoder_line(&CompactStatus {
        implementation: IMPL_RUST.to_owned(),
        version: core.settings().version.clone(),
        pid: core.pid(),
        features: core.features(),
    })
}

fn fingerprint_of(noise_pub: &str) -> String {
    b64::decode_key(noise_pub)
        .map(|k| fingerprint(&k))
        .unwrap_or_default()
}

/// The `ls` answer (Go's `ls`).
pub fn ls(core: &Core) -> LsReply<MemberJson> {
    let v = core.view();
    let uplink = core.relays().uplink_state();
    let cfg = core.config();
    let extras = core.ls_extras();
    let traffic = core.ports().traffic.map(|t| t.totals()).unwrap_or_default();
    let me = &core.keys().node_id;
    let revoked = v
        .sorted_revoked()
        .into_iter()
        .map(|m| LsRevoked {
            traffic_24h: traffic.members.get(&m.node_id).cloned(),
            member: MemberJson(m),
        })
        .collect();
    let members = v
        .sorted_members()
        .into_iter()
        .map(|m| {
            let is_self = &m.node_id == me;
            let seen = if is_self {
                None
            } else {
                core.seen(&m.sign_pub)
            };
            let admitted_by_name = v
                .members
                .get(&m.admitted_by)
                .or_else(|| v.revoked.get(&m.admitted_by))
                .map(|a| a.name.clone())
                .unwrap_or_default();
            LsMember {
                fingerprint: fingerprint_of(&m.noise_pub),
                is_self,
                online: if is_self {
                    uplink == "up"
                } else {
                    seen.as_ref().is_some_and(|s| s.online)
                },
                last_seen: seen.as_ref().map_or(0, |s| s.at_ms),
                admitted_by_name,
                relay: seen.map(|s| s.relay).unwrap_or_default(),
                traffic_24h: traffic.members.get(&m.node_id).cloned(),
                member: MemberJson(m),
            }
        })
        .collect();
    LsReply {
        self_id: me.clone(),
        mesh_id: v.mesh_id.clone(),
        relay: cfg.relay_list().first().cloned().unwrap_or_default(),
        uplink,
        members,
        revoked,
        account: v.account.as_ref().map(account_of),
        locked: v.locked,
        pending: extras.pending,
        unforgotten: extras
            .unforgotten
            .into_iter()
            .map(|mut u| {
                u.name = v
                    .revoked_by_node_id(&u.node_id)
                    .map(|m| m.name.clone())
                    .unwrap_or_default();
                u
            })
            .collect(),
        save_error: core.save_error(),
        records: i64::try_from(core.records()).unwrap_or(i64::MAX),
        host_keys_error: extras.host_keys_error,
        relays_24h: traffic.relays,
        traffic_since: traffic.since,
        traffic_reading: 1,
    }
}

/// The `ls` line.
pub fn ls_line(core: &Core) -> Vec<u8> {
    encoder_line(&ls(core))
}
