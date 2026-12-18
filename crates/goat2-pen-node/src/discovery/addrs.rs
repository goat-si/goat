//! The signed addrs record: this node's stable direct addresses (its settled Tailscale addresses and the addresses
//! `GOAT2_PEN_DIRECT_ADDRS` names, each only while a listener serves it, at most 8) signed into the mesh whenever they
//! differ from what it last published there, through the single mesh writer ([`Core::commit_mesh`]).
//!
//! `addrs.json` (Go's format, so a home moves between the implementations) keeps the list this node last signed, the
//! mesh and its signer counter and key: a record a lineage's share evicted is not signed again for an unchanged list,
//! and a node that joined another mesh signs its list there. Records are compared by their counter, so a withdrawal
//! (an empty list) is told apart from none. A record whose mesh save failed is remembered for this run only and
//! written to `addrs.json` once the mesh is saved; one lost with an unsaved set is signed again after a restart.
//! Pushing the record to the other members is the membership lane's sync (P2-B), which sees the commit's
//! `ViewChanged`.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/addrs.go` (`advertisedEndpoints`, `addrsFile`,
//! `signedAddrs`, `addrsLoop`, `recordedAddrs`, `noteSignedAddrs`, `addrsPublished`, `checkAddrs`, `signAddrs`) and
//! `direct.go` (`kickAddrsLocked`).
//!
//! [`Core::commit_mesh`]: crate::runtime::Core::commit_mesh

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_pen_net::clock::Cancel;
use goat2_pen_proto::mesh::record::{RecordFields, TYPE_ADDRS, valid_addr};
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::strictjson::{Fields, Value};
use goat2_pen_store::mesh_file::MeshFile;

use super::direct::Direct;
use super::rules::serving;
use crate::runtime::Core;

/// Where the last signed list is kept (`addrsFile`).
pub const ADDRS_FILE: &str = "addrs.json";
/// The most addresses one record holds.
pub const MAX_RECORD_ADDRS: usize = 8;

/// One signed list (`signedAddrs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignedAddrs {
    pub mesh: String,
    pub addrs: Vec<String>,
    /// The signer counter of the record that carried `addrs`, and its signer.
    pub n: u64,
    pub key: String,
}

impl SignedAddrs {
    /// `addrs.json` as Go writes it.
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("mesh".into(), Value::str(&self.mesh)),
            ("addrs".into(), Value::strings(Some(&self.addrs))),
            ("n".into(), Value::int(self.n)),
            ("key".into(), Value::str(&self.key)),
        ])
    }

    /// `addrs.json` as Go reads it.
    pub fn from_value(v: &Value) -> Option<Self> {
        let f = Fields::of(v, &["mesh", "addrs", "n", "key"]).ok()?;
        Some(SignedAddrs {
            mesh: f.string("mesh").ok()?,
            addrs: f.strings("addrs").ok()?.unwrap_or_default(),
            n: f.u64("n").ok()?,
            key: f.string("key").ok()?,
        })
    }
}

/// What this run remembers of its signing (`addrsSigned`, `addrsOnFile`, `addrsUnsaved`).
#[derive(Debug, Default)]
pub(crate) struct AddrsMemo {
    signed: Option<SignedAddrs>,
    on_file: bool,
    unsaved: bool,
}

/// `addrsPublished`: the view's latest record, unless the one recorded as signed is newer (a share evicted it).
fn published<'a>(me: &'a Member, rec: Option<&'a SignedAddrs>) -> (&'a [String], u64) {
    match rec {
        Some(r) if r.n > me.addrs_n => (&r.addrs, r.n),
        _ => (me.addrs.as_deref().unwrap_or(&[]), me.addrs_n),
    }
}

/// The check at the append itself, under the mesh writer: the set is still the mesh the list was made for, this node
/// is still a member of it (a revoke, its own leave included, may have committed since the list was read), and the
/// run has not ended (stop, fail-closed, shutdown).
pub(crate) fn may_sign(mf: &mut MeshFile, mesh: &str, me: &str, ended: bool) -> Result<(), String> {
    if ended {
        return Err("addrs: the run ended; nothing is signed".into());
    }
    if mf.set.mesh_id != mesh {
        return Err("addrs: the mesh changed; the next check signs in the new one".into());
    }
    if !mf.set.view().members.contains_key(me) {
        return Err("addrs: this node is no longer a member of its mesh".into());
    }
    Ok(())
}

impl Direct {
    /// `advertisedEndpoints`: what the addrs record should hold.
    pub(crate) fn advertised_endpoints(&self) -> Vec<String> {
        let listeners = self.reachable();
        if listeners.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        let mut add = |ip: IpAddr| {
            if let Some(ap) = serving(&listeners, ip) {
                let s = ap.to_string();
                if valid_addr(&s) && !out.contains(&s) {
                    out.push(s);
                }
            }
        };
        for s in &self.opts.direct_addrs {
            if let Ok(ip) = s.parse::<IpAddr>() {
                add(ip);
            }
        }
        for ip in self.settled_tailnet() {
            add(ip);
        }
        out.sort();
        out.truncate(MAX_RECORD_ADDRS);
        out
    }

    /// `recordedAddrs`: the list recorded as signed in `mesh` (memory, else the file) and whether it is on file.
    fn recorded(
        &self,
        core: &Core,
        memo: &mut AddrsMemo,
        mesh: &str,
    ) -> Option<(SignedAddrs, bool)> {
        let key = &self.keys().sign_pub;
        if let Some(s) = memo
            .signed
            .as_ref()
            .filter(|s| s.mesh == mesh && &s.key == key)
        {
            return Some((s.clone(), memo.on_file));
        }
        let f = core
            .home()
            .read_json(ADDRS_FILE)
            .ok()
            .flatten()
            .and_then(|v| SignedAddrs::from_value(&v))
            .filter(|f| f.mesh == mesh && &f.key == key)?;
        memo.signed = Some(f.clone());
        memo.on_file = true;
        Some((f, true))
    }

    /// `noteSignedAddrs`: in memory first, so a failed write never signs the same list again.
    fn note_signed(&self, core: &Core, memo: &mut AddrsMemo, s: SignedAddrs) {
        memo.on_file = core
            .home()
            .write_json(ADDRS_FILE, &s.to_value(), 0o600)
            .is_ok();
        memo.signed = Some(s);
        if !memo.on_file {
            core.log("addrs: could not record the signed list; retrying at the next check");
        }
    }

    /// `checkAddrs` / `signAddrs`: signs an addrs record when the stable addresses differ from what this node
    /// published in its mesh; true when it signed (the commit published the view). mDNS follows a signed change.
    pub(crate) async fn check_addrs(self: &Arc<Self>, core: &Arc<Core>) -> bool {
        let signed = self.sign_addrs(core);
        if signed {
            self.refresh_mdns(core).await;
        }
        signed
    }

    fn sign_addrs(&self, core: &Arc<Core>) -> bool {
        let mut memo = self.addrs.lock().unwrap_or_else(|e| e.into_inner());
        let keys = self.keys();
        let view = core.view();
        let Some(me) = view.members.get(&keys.sign_pub) else {
            return false;
        };
        let mesh = view.mesh_id.clone();
        let want = self.advertised_endpoints();
        if memo.unsaved && core.save_error().is_empty() {
            // mesh.json now holds the record its first save missed: it may be recorded.
            memo.unsaved = false;
            memo.on_file = false;
        }
        let rec = self.recorded(core, &mut memo, &mesh);
        if let Some((r, false)) = &rec
            && !memo.unsaved
        {
            self.note_signed(core, &mut memo, r.clone());
        }
        let (pub_addrs, pub_n) = published(me, rec.as_ref().map(|(r, _)| r));
        if pub_n > 0 && pub_addrs == want.as_slice() || pub_n == 0 && want.is_empty() {
            return false;
        }
        let at = core.now_ms();
        let fields = RecordFields {
            addrs: Some(want.clone()),
            ..RecordFields::default()
        };
        let Some(id) = keys.id.clone() else {
            return false;
        };
        let res = core.commit_mesh(|mf| {
            let ended = self.ended() || core.bus().stop_reason().is_some();
            may_sign(mf, &mesh, &keys.sign_pub, ended)?;
            mf.set
                .append(&id, TYPE_ADDRS, at, &fields)
                .map_err(|e| e.to_string())
        });
        let c = match res {
            Ok(c) => c,
            Err(e) => {
                core.log(&format!("addrs: {e}"));
                return false;
            }
        };
        let s = SignedAddrs {
            mesh,
            addrs: want,
            n: c.value.b.n,
            key: keys.sign_pub.clone(),
        };
        if let Some(e) = c.save_error {
            // Signed and in the view, but not in mesh.json: remembered for this run only, never on file.
            core.log(&format!("addrs: {e}"));
            *memo = AddrsMemo {
                signed: Some(s),
                on_file: false,
                unsaved: true,
            };
            return true;
        }
        memo.unsaved = false;
        self.note_signed(core, &mut memo, s);
        true
    }

    /// `kickAddrsLocked`: one worker at a time, run again while kicks keep coming; never spawned after the run.
    pub(crate) fn kick_addrs(self: &Arc<Self>, core: &Arc<Core>, run: &Cancel) {
        self.addrs_dirty.store(true, Ordering::SeqCst);
        if self
            .addrs_queued
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
            || run.is_cancelled()
        {
            if run.is_cancelled() {
                self.addrs_queued.store(false, Ordering::SeqCst);
            }
            return;
        }
        let (me, core, run) = (Arc::clone(self), Arc::clone(core), run.clone());
        self.spawn(async move {
            loop {
                me.addrs_dirty.store(false, Ordering::SeqCst);
                if run.is_cancelled() {
                    me.addrs_queued.store(false, Ordering::SeqCst);
                    return;
                }
                me.check_addrs(&core).await;
                if me.addrs_dirty.load(Ordering::SeqCst) {
                    continue;
                }
                me.addrs_queued.store(false, Ordering::SeqCst);
                if !me.addrs_dirty.load(Ordering::SeqCst)
                    || me
                        .addrs_queued
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                {
                    return;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_round_trips_in_go_shape() {
        let s = SignedAddrs {
            mesh: "m".into(),
            addrs: vec!["10.0.0.1:47021".into()],
            n: 7,
            key: "k".into(),
        };
        let v = s.to_value();
        assert_eq!(
            String::from_utf8(goat2_pen_proto::strictjson::encode(&v)).unwrap(),
            r#"{"mesh":"m","addrs":["10.0.0.1:47021"],"n":7,"key":"k"}"#
        );
        assert_eq!(SignedAddrs::from_value(&v), Some(s));
        let empty = SignedAddrs::default().to_value();
        assert!(
            String::from_utf8(goat2_pen_proto::strictjson::encode(&empty))
                .unwrap()
                .contains(r#""addrs":[]"#)
        );
    }

    #[test]
    fn a_newer_recorded_record_wins_over_the_view() {
        let me = Member {
            addrs: Some(vec!["10.0.0.1:1".into()]),
            addrs_n: 3,
            ..Member::default()
        };
        let rec = SignedAddrs {
            addrs: vec![],
            n: 4,
            ..SignedAddrs::default()
        };
        assert_eq!(published(&me, Some(&rec)), (&[][..], 4));
        let older = SignedAddrs { n: 2, ..rec };
        assert_eq!(published(&me, Some(&older)).1, 3);
    }

    /// A signer that read the view before a revoke of this node committed is refused at the append, under the
    /// writer: the list never lands after the leave, whatever order the two took the writer in.
    #[test]
    fn the_append_rechecks_membership_mesh_and_run() {
        use goat2_pen_proto::mesh::record::{EPOCH_SHARED, TYPE_REVOKE};
        use goat2_pen_proto::wire::ChannelTag;
        let dir = tempfile::tempdir().unwrap();
        let home = goat2_pen_store::Home::open_dir_with(
            ChannelTag::Release,
            &dir.path().join("pen"),
            Some(dir.path()),
        )
        .unwrap();
        let (id, _) = home.ensure_identity().unwrap();
        let mut mf = MeshFile::found(&home, EPOCH_SHARED, &id, "n", 1_700_000_000_000).unwrap();
        let mesh = mf.set.mesh_id.clone();
        let me = id.sign_pub_b64();
        assert_eq!(may_sign(&mut mf, &mesh, &me, false), Ok(()));
        assert!(may_sign(&mut mf, &mesh, &me, true).is_err());
        assert!(may_sign(&mut mf, "another", &me, false).is_err());
        let revoke = RecordFields {
            subjects: Some(vec![me.clone()]),
            ..RecordFields::default()
        };
        mf.set
            .append(&id, TYPE_REVOKE, 1_700_000_000_001, &revoke)
            .unwrap();
        assert_eq!(
            may_sign(&mut mf, &mesh, &me, false),
            Err("addrs: this node is no longer a member of its mesh".into())
        );
    }
}
