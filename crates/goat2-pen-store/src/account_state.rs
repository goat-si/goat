//! The D7a check: lists the account and deletion state a home holds, so a daemon that cannot honour it yet refuses the
//! home, and every transition that would bring it in.
//!
//! [`check_home`] is a read-only probe of the folder: it never creates, locks, restricts or writes anything (it does
//! not open the home through [`crate::dirs::Home`]), so a daemon runs it before `daemon.lock`, any write and the
//! control socket. [`check_view`] and [`check_merge`] judge a candidate mesh view before it is committed, and
//! [`crate::mesh_file::MeshFile::save_file`] takes the same rule as a guard on the records it would write, so a
//! concurrent disk merge is judged too.
//!
//! Owner: lane P1-B (store + mesh). Ports: the files Go reads in `pen/internal/daemon/daemon.go` (the deletion hold,
//! fail closed), `account.go` (`account_state.json`, `entitlement.token`, `delete_intent.json`,
//! `account-signed-out`), `signout.go` (`signout.pending`), `account_room_key.go`, `temp_web.go`, `pending.go`,
//! `ops.go` (`joined.json`), `pen/internal/cli/login.go` (`login.json`) and the mesh view (account binding, lock).

use std::fmt;
use std::io;
use std::path::Path;

use goat2_pen_proto::mesh::record::Record;
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_proto::wire::ChannelTag;
use zeroize::Zeroizing;

use crate::atomic::read_file_zeroizing;
use crate::error::sanitize_json_msg;
use crate::mesh_file::{JOINED_FILE, MESH_FILE, StoreFile};
use crate::pending::{PENDING_FILE, PendingFile};

pub const ACCOUNT_STATE_FILE: &str = "account_state.json";
pub const ENTITLEMENT_TOKEN_FILE: &str = "entitlement.token";
pub const LOGIN_FILE: &str = "login.json";
pub const ACCOUNT_SIGNED_OUT_FILE: &str = "account-signed-out";
pub const SIGNOUT_PENDING_FILE: &str = "signout.pending";
pub const DELETE_INTENT_FILE: &str = "delete_intent.json";
pub const ACCOUNT_DELETED_HOLD_FILE: &str = "account-deleted.hold";
pub const ACCOUNT_ROOM_STATE_FILE: &str = "account-room-state.json";
pub const ACCOUNT_ROOM_KEY_FILE: &str = "account-room-key.json";
pub const TEMP_WEB_REVOCATIONS_FILE: &str = "temp-web-revocations.json";

/// Files whose presence alone (anything but a definite "does not exist", empty files and unreadable ones included)
/// is state the Rust daemon cannot honour yet.
pub const PRESENCE_FILES: &[&str] = &[
    ENTITLEMENT_TOKEN_FILE,
    LOGIN_FILE,
    ACCOUNT_SIGNED_OUT_FILE,
    SIGNOUT_PENDING_FILE,
    DELETE_INTENT_FILE,
    ACCOUNT_DELETED_HOLD_FILE,
    ACCOUNT_ROOM_STATE_FILE,
    ACCOUNT_ROOM_KEY_FILE,
    TEMP_WEB_REVOCATIONS_FILE,
];

/// Why a home or a transition is refused: the file (or `mesh` for a transition) and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub file: String,
    pub reason: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {}; goat2-pen-rust cannot honour it yet, run the Go goat2-pen on this home",
            self.file, self.reason
        )
    }
}

impl std::error::Error for Refusal {}

fn refuse(file: &str, reason: impl Into<String>) -> Refusal {
    Refusal {
        file: file.to_owned(),
        reason: reason.into(),
    }
}

/// Reads `name` in `dir`: `Ok(None)` only when it definitely does not exist.
fn read(dir: &Path, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Refusal> {
    match read_file_zeroizing(&dir.join(name)) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(refuse(name, format!("unreadable ({e})"))),
    }
}

/// Whether `name` exists, by metadata only (Go's `os.Stat`): the file is never opened, so a secret is not read and a
/// special file cannot block; anything but a definite "does not exist" counts as present.
fn present(dir: &Path, name: &str) -> Result<bool, Refusal> {
    match std::fs::metadata(dir.join(name)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(refuse(name, format!("cannot be inspected ({e})"))),
    }
}

/// `mesh.Load` of `name` without the home: the replayed view, or a refusal naming a file that does not load.
fn mesh_view(dir: &Path, ch: ChannelTag, name: &str) -> Result<Option<View>, Refusal> {
    let Some(b) = read(dir, name)? else {
        return Ok(None);
    };
    let v = strictjson::parse(&b).map_err(|e| refuse(name, format!("does not parse ({e})")))?;
    let f = StoreFile::from_value(name, &v)
        .map_err(|e| refuse(name, format!("does not decode ({e})")))?;
    Ok(Some(f.into_set(ch).compute_view()))
}

/// The transition rule: a view that binds an account or has a lock-on record in force (never the fail-closed default
/// lock of a mesh without lock records).
pub fn check_view(v: &View) -> Result<(), Refusal> {
    if v.account.is_some() {
        return Err(refuse("mesh", "the mesh binds an account"));
    }
    if v.explicit_lock {
        return Err(refuse("mesh", "the mesh is locked"));
    }
    Ok(())
}

/// Judges a merge before it is committed: `set` is left untouched; the merge runs on a copy and the view replayed
/// from the copy's records is checked. A batch that also carries a revoke is refused whole, so the caller must stop
/// trusting its old view (fail closed).
///
/// The view is computed afresh, never taken from the set's cache: as in Go, a shared-epoch merge that only drops
/// records (a resent record taking a share place again) replaces the kept set but leaves the cached view as it was.
pub fn check_merge(set: &RecordSet, incoming: &[Record]) -> Result<(), Refusal> {
    let mut candidate = set.clone();
    candidate.merge(incoming);
    check_view(&candidate.compute_view())
}

/// The startup probe of D7a: `Ok(())` when `dir` holds no account or deletion state; otherwise the first file found.
pub fn check_home(dir: &Path, ch: ChannelTag) -> Result<(), Refusal> {
    if let Some(b) = read(dir, ACCOUNT_STATE_FILE)? {
        let v = strictjson::parse(&b).map_err(|e| {
            refuse(
                ACCOUNT_STATE_FILE,
                format!("does not parse ({})", sanitize_json_msg(&e.to_string())),
            )
        })?;
        let account = Zeroizing::new(match &v {
            Value::Object(_) => strictjson::Fields::of(&v, &["accountId"])
                .and_then(|f| f.string("accountId"))
                .map_err(|e| {
                    refuse(
                        ACCOUNT_STATE_FILE,
                        format!("does not decode ({})", sanitize_json_msg(&e.to_string())),
                    )
                })?,
            Value::Null => String::new(),
            _ => return Err(refuse(ACCOUNT_STATE_FILE, "does not decode")),
        });
        if !account.trim().is_empty() {
            return Err(refuse(ACCOUNT_STATE_FILE, "holds a signed-in account"));
        }
    }
    for name in PRESENCE_FILES {
        if present(dir, name)? {
            return Err(refuse(name, "is present"));
        }
    }
    if let Some(b) = read(dir, PENDING_FILE)? {
        let v = strictjson::parse(&b).map_err(|e| {
            refuse(
                PENDING_FILE,
                format!("does not parse ({})", sanitize_json_msg(&e.to_string())),
            )
        })?;
        let f = PendingFile::from_value(&v).map_err(|e| {
            refuse(
                PENDING_FILE,
                format!("does not decode ({})", sanitize_json_msg(&e.to_string())),
            )
        })?;
        if f.holds_any() {
            return Err(refuse(
                PENDING_FILE,
                "holds queued account requests or denied keys",
            ));
        }
    }
    for name in [JOINED_FILE, MESH_FILE] {
        if let Some(v) = mesh_view(dir, ch, name)? {
            check_view(&v).map_err(|r| refuse(name, r.reason))?;
        }
    }
    Ok(())
}
