//! `mesh.json` (and `joined.json`): the node's record set on disk. Loading re-verifies every record; saving takes
//! `state.lock`, reads the file and writes the union of its records with this set's when the file holds the same mesh
//! (records only grow), refuses when it holds another mesh (unless adopting) or was removed after this set had it, and
//! never writes once retired. A save can carry a D7a guard that sees the view of exactly what would be written.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/mesh/store.go` (`Load`, `LoadFile`, `Found*`, `SaveFile`,
//! `writeLocked`, `Adopt`, `Retire`, `Unsaved`), `owner.go` (`FoundWithOwner*`).

use std::collections::HashSet;

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{
    self, Card, Record, RecordFields, TYPE_FOUND, TYPE_OWNER, hash_of,
};
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::mesh::shares::{bare_of, select_shares};
use goat2_pen_proto::mesh::view::{View, canonical_order, canonical_order_bare};
use goat2_pen_proto::mesh::{MeshError, owner};
use goat2_pen_proto::strictjson::{Fields, Value};
use goat2_pen_proto::wire::ChannelTag;

use crate::dirs::Home;
use crate::error::{Result, StoreError};

/// The node's mesh file.
pub const MESH_FILE: &str = "mesh.json";
/// Where `goat2-pen login` leaves a joined mesh for a running daemon to adopt.
pub const JOINED_FILE: &str = "joined.json";

/// `ErrReplaced`.
pub const ERR_REPLACED: &str =
    "mesh: the state folder now holds another mesh; this set is not saved";
/// `ErrRemoved`.
pub const ERR_REMOVED: &str = "mesh: the mesh file was removed; this set is not saved";

/// Go's `storeFile` as read: records that did not decode make the whole file an error, as in Go.
#[derive(Debug, Clone, Default)]
pub struct StoreFile {
    pub mesh_id: String,
    pub records: Vec<Record>,
    pub self_n: u64,
    pub self_last: String,
    pub shares: bool,
}

const NAMES: &[&str] = &["meshId", "records", "pool", "selfN", "selfLast", "shares"];

impl StoreFile {
    /// Go's `json.Unmarshal` into `storeFile` (`null` record elements are skipped, as Go's nil `*Record` is).
    pub fn from_value(file: &str, v: &Value) -> Result<Self> {
        let e = |x| StoreError::json(file, x);
        let f = Fields::of(v, NAMES).map_err(e)?;
        let elem = |r: &Value| match r {
            Value::Null => Ok(None),
            r => Record::from_value(r)
                .map(Some)
                .map_err(|x| goat2_pen_proto::strictjson::Error(x.0)),
        };
        let records = f
            .list("records", elem)
            .map_err(e)?
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();
        // The pool is not kept, but Go still decodes it.
        f.list("pool", elem).map_err(e)?;
        Ok(StoreFile {
            mesh_id: f.string("meshId").map_err(e)?,
            records,
            self_n: f.u64("selfN").map_err(e)?,
            self_last: f.string("selfLast").map_err(e)?,
            shares: f.bool("shares").map_err(e)?,
        })
    }

    fn to_value(&self, records: &[&Record]) -> Value {
        let mut m = vec![
            ("meshId".into(), Value::str(&self.mesh_id)),
            (
                "records".into(),
                Value::Array(records.iter().map(|r| r.to_value()).collect()),
            ),
            ("pool".into(), Value::Array(Vec::new())),
            ("selfN".into(), Value::int(self.self_n)),
        ];
        if !self.self_last.is_empty() {
            m.push(("selfLast".into(), Value::str(&self.self_last)));
        }
        if self.shares {
            m.push(("shares".into(), Value::Bool(true)));
        }
        Value::Object(m)
    }

    /// `LoadFile`'s replay: the saved set reloads whole (caps apply to records from peers).
    pub fn into_set(self, ch: ChannelTag) -> RecordSet {
        let mut s = RecordSet::new(ch, &self.mesh_id);
        s.shares = self.shares;
        s.uncapped = true;
        s.merge_inner(&self.records);
        s.uncapped = false;
        s.self_n = self.self_n;
        s.self_last = self.self_last;
        s.invalidate();
        s.changes = 0;
        s
    }
}

/// A D7a guard on a save: sees the view of the records about to be written and refuses with a reason.
pub type SaveGuard<'a> = &'a dyn Fn(&View) -> std::result::Result<(), String>;

/// The node's record set and its file state (Go's `Store` with `st`).
#[derive(Debug, Clone)]
pub struct MeshFile {
    pub set: RecordSet,
    on_disk: HashSet<String>,
    adopt: bool,
    retired: bool,
    saved: u64,
}

impl MeshFile {
    /// A set with no file yet (`NewStore` with a state directory).
    pub fn new(set: RecordSet) -> Self {
        MeshFile {
            set,
            on_disk: HashSet::new(),
            adopt: false,
            retired: false,
            saved: 0,
        }
    }

    /// `Load`: `None` when there is no mesh.json.
    pub fn load(home: &Home) -> Result<Option<MeshFile>> {
        MeshFile::load_file(home, MESH_FILE)
    }

    /// `LoadFile`: a saved set from `name`; it saves to mesh.json.
    pub fn load_file(home: &Home, name: &str) -> Result<Option<MeshFile>> {
        let Some(v) = home.read_json(name)? else {
            return Ok(None);
        };
        let set = StoreFile::from_value(name, &v)?.into_set(home.channel());
        let mut m = MeshFile::new(set);
        m.on_disk.insert(name.to_owned());
        Ok(Some(m))
    }

    /// `Adopt`: the next save may replace a file holding another mesh.
    pub fn adopt(&mut self) {
        self.adopt = true;
    }

    /// `Retire`: this set never writes again.
    pub fn retire(&mut self) {
        self.retired = true;
    }

    /// `Unsaved`: records mesh.json has not received.
    pub fn unsaved(&self) -> bool {
        self.set.changes != self.saved
    }

    /// `Save`.
    pub fn save(&mut self, home: &Home) -> Result<()> {
        self.save_file(home, MESH_FILE, None)
    }

    /// `SaveFile`, with an optional D7a guard on what would be written.
    pub fn save_file(
        &mut self,
        home: &Home,
        name: &str,
        guard: Option<SaveGuard<'_>>,
    ) -> Result<()> {
        if self.retired {
            return Ok(());
        }
        let generation = self.set.changes;
        let known = self.on_disk.contains(name);
        let mut f = StoreFile {
            mesh_id: self.set.mesh_id.clone(),
            records: Vec::new(),
            self_n: self.set.self_n,
            self_last: self.set.self_last.clone(),
            shares: self.set.shares,
        };
        let mut recs: Vec<Record> = self.set.all().into_iter().cloned().collect();
        {
            let _g = home.lock()?;
            let disk = match home.read_json(name) {
                Ok(None) => None,
                Ok(Some(v)) => match StoreFile::from_value(name, &v) {
                    Ok(d) => Some(d),
                    Err(e) if !self.adopt => return Err(e),
                    Err(_) => None,
                },
                Err(e) if !self.adopt => return Err(e),
                Err(_) => None,
            };
            match &disk {
                None if known && !self.adopt => {
                    return Err(StoreError::Mesh(MeshError(ERR_REMOVED.into())));
                }
                Some(d) if d.mesh_id != self.set.mesh_id && !self.adopt => {
                    return Err(StoreError::Mesh(MeshError(ERR_REPLACED.into())));
                }
                Some(d) if d.mesh_id == self.set.mesh_id => {
                    let mut have: HashSet<String> = recs.iter().map(|r| r.hash.clone()).collect();
                    for r in &d.records {
                        if have.contains(&hash_of(&r.body)) {
                            continue;
                        }
                        let mut v = Record::new(r.body.clone(), r.sig.clone());
                        if v.verify(home.channel()).is_ok()
                            && self.set.belongs_to(&v, self.set.version)
                        {
                            have.insert(v.hash.clone());
                            recs.push(v);
                        }
                    }
                    if d.self_n > f.self_n {
                        f.self_n = d.self_n;
                        f.self_last.clone_from(&d.self_last);
                    }
                }
                _ => {}
            }
            let refs: Vec<&Record> = recs.iter().collect();
            let ordered: Vec<&Record> = if f.shares {
                let (kept, _) = select_shares(&self.set.mesh_id, &refs);
                let bare = bare_of(&kept);
                let kept: Vec<&Record> = kept.values().copied().collect();
                canonical_order_bare(&kept, &bare)
            } else {
                canonical_order(&refs)
            };
            if let Some(guard) = guard {
                // The view of exactly what the next load of this file gives (its admission checks included).
                let candidate = StoreFile {
                    records: ordered
                        .iter()
                        .map(|r| Record::new(r.body.clone(), r.sig.clone()))
                        .collect(),
                    ..f.clone()
                };
                guard(&candidate.into_set(home.channel()).compute_view())
                    .map_err(StoreError::Refused)?;
            }
            home.write_json(name, &f.to_value(&ordered), 0o600)?;
        }
        self.on_disk.insert(name.to_owned());
        self.adopt = false;
        if name == MESH_FILE && generation > self.saved {
            self.saved = generation;
        }
        Ok(())
    }

    /// `FoundV`: a new mesh with `id` as its only member, saved.
    pub fn found(
        home: &Home,
        version: i64,
        id: &PenIdentity,
        name: &str,
        at: i64,
    ) -> Result<MeshFile> {
        let found = found_record(home.channel(), version, id, name, at)?;
        let mut set = RecordSet::new(home.channel(), &record::mesh_id_of(&found));
        set.self_key = id.sign_pub_b64();
        set.merge(std::slice::from_ref(&found));
        set.self_n = 1;
        set.self_last.clone_from(&found.hash);
        let mut m = MeshFile::new(set);
        m.save(home)?;
        Ok(m)
    }

    /// `FoundWithOwnerProfile`: a new shared-epoch mesh with an initial owner record (lamport 1), saved.
    pub fn found_with_owner(
        home: &Home,
        id: &PenIdentity,
        name: &str,
        owner_name: &str,
        account_id: &str,
        avatar: &str,
        at: i64,
    ) -> Result<MeshFile> {
        if !owner::valid_owner_name(owner_name)
            || (!account_id.is_empty() && !owner::valid_owner_account_id(account_id))
            || (!avatar.is_empty() && !owner::valid_owner_avatar(avatar))
        {
            return Err(StoreError::Mesh(MeshError(
                "mesh: invalid owner profile".into(),
            )));
        }
        let ch = home.channel();
        let found = found_record(ch, record::EPOCH_SHARED, id, name, at)?;
        let mesh_id = record::mesh_id_of(&found);
        let f = RecordFields {
            owner_name: owner_name.into(),
            account_id: account_id.into(),
            avatar: avatar.into(),
            lamport: 1,
            updated_at: at,
            ..RecordFields::default()
        };
        let own = record::sign_v(
            record::EPOCH_SHARED,
            id,
            ch,
            &mesh_id,
            TYPE_OWNER,
            2,
            Some(std::slice::from_ref(&found.hash)),
            at,
            &f,
        )?;
        let mut set = RecordSet::new(ch, &mesh_id);
        set.self_key = id.sign_pub_b64();
        set.merge(&[found, own.clone()]);
        if set.len() != 2 {
            return Err(StoreError::Mesh(MeshError(
                "mesh: founding owner record was not stored".into(),
            )));
        }
        set.self_n = 2;
        set.self_last = own.hash;
        let mut m = MeshFile::new(set);
        m.save(home)?;
        Ok(m)
    }
}

fn found_record(
    ch: ChannelTag,
    version: i64,
    id: &PenIdentity,
    name: &str,
    at: i64,
) -> Result<Record> {
    let mut nonce = [0u8; record::NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|e| StoreError::Refused(e.to_string()))?;
    let card = Card::make(id, ch, "-", "-", &b64::encode(&nonce), name)?;
    let f = RecordFields {
        card: Some(card),
        ..RecordFields::default()
    };
    Ok(record::sign_v(
        version, id, ch, "-", TYPE_FOUND, 1, None, at, &f,
    )?)
}
