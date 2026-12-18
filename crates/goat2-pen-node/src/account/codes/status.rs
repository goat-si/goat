//! `invite.status`: one invite read together with the record set (`StatusOf`). The core's mesh writer is held, then
//! the book's lock, the order of a burn (P2-B's served join burns inside the writer's commit), so a burn is never seen
//! without the admit signed in the same hold; the clock is read under both. An expired bound invite is settled before
//! it is reported, and when that write fails the answer is the error, never `expired`.
//!
//! Ports `pen/internal/mesh/invitestatus.go:20-87` (`InviteBurnedUnsaved`, `StatusOf`, `admitOfLocked`).
//!
//! Owner: lane P2-G (account), part `codes`.

use goat2_pen_proto::control::bound::InviteStatus;
use goat2_pen_store::offers::{INVITE_ABSENT, INVITE_BURNED, INVITE_EXPIRED, INVITE_LIVE};

use super::book::{expired, status_entry};
use super::port::{BoundBook, run};
use crate::runtime::Core;

/// `InviteBurnedUnsaved`: burned, with the admit in memory while the record set holds changes not yet on disk.
pub(crate) const INVITE_BURNED_UNSAVED: &str = "burned-unsaved";

/// `StatusOf` for the invite named by `id` or `mint` (exactly one is set).
pub(crate) fn status_of(
    core: &Core,
    book: &dyn BoundBook,
    id: &str,
    mint: &str,
) -> Result<InviteStatus, String> {
    let mut w = core.mesh.lock().unwrap_or_else(|e| e.into_inner());
    let (found, now) = run(book, &|| core.now_ms(), |t| {
        let (x, change) = status_entry(t, id, mint);
        Ok(((x, t.now), change))
    })?;
    let mut out = InviteStatus {
        t: "invite-status".into(),
        invite_id: id.into(),
        mint_id: mint.into(),
        state: INVITE_ABSENT.into(),
        ..InviteStatus::default()
    };
    let Some(x) = found else {
        return Ok(out);
    };
    out.invite_id.clone_from(&x.id);
    out.mint_id.clone_from(&x.mint_id);
    if x.state.is_empty() && expired(&x, now) {
        out.state = INVITE_EXPIRED.into();
    } else if x.state.is_empty() {
        out.state = INVITE_LIVE.into();
        out.expires_at = x.expires_at;
    } else if x.state != INVITE_BURNED {
        out.state.clone_from(&x.state);
    } else {
        out.state = INVITE_BURNED.into();
        out.nonce.clone_from(&x.nonce);
        let Some(sub) = x.subject.as_ref() else {
            return Ok(out);
        };
        let Some(admit) = w.set.admit_of(&x.nonce, sub).map(|r| r.hash.clone()) else {
            return Ok(out);
        };
        let member = w.set.view().members.contains_key(&sub.sign_pub);
        out.admit = admit;
        out.member = Some(member);
        // the node's set always has a state folder, so Go's `s.st != nil` holds
        if w.unsaved() {
            out.state = INVITE_BURNED_UNSAVED.into();
        }
    }
    Ok(out)
}

