//! The direct-address ask (contract "Direct addresses", v1.5; `DeskPath::Addrs`): a phone the goat2 registration lists
//! asks this node, over a kind 0x01 `addrs` session, where it may dial it directly, and gets one record (the direct
//! candidates and the relays a phone may use) before a 1000 close.
//!
//! Admission (`admitAddrs`, before message 2): only a key the current goat2 registration lists, that is not a member or
//! a revoked member, and only with a free phone slot (the slots client sessions share, [`super::Clients::phone_slots`]).
//! A member, an unlisted key or any other caller gets 4401, as from a node older than 1.5, so it learns nothing; a
//! listed key that finds no free slot gets 4429 and asks again later. After the key confirmation the same checks run
//! again (`addrsStillListed`), then the record is sent (`serveAddrs`) and the slot returns once the session ends.
//!
//! Owner: lane P2-H (phones and browsers), added by the P2-2b integration. Ports `admitAddrs`, `addrsStillListed`
//! and `serveAddrs` (`pen/internal/daemon/directaddrs.go:16-80`).

use std::sync::Arc;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{BoxConn, Link as _};
use goat2_pen_proto::control::holder::CLIENTS_SERVICE;
use goat2_pen_proto::identity::encode_b64url;
use goat2_pen_proto::pen::wire::allowed_relays;
use goat2_pen_proto::wire::close_code;

use super::Clients;
use super::admission::{ClientSlot, Refusal, member_or_revoked};
use super::ports::{DirectAddrs, Holder};
use super::slots::path_of;
use crate::discovery::Direct;
use crate::runtime::Core;
use crate::sessions::{Secure, Ticket};

/// What an admitted ask keeps until its session ends: the registration that listed the key and the phone slot.
#[derive(Debug)]
pub struct AddrsTicket {
    reg: String,
    _slot: ClientSlot,
}

/// The mesh relays (configured, then learned) a node offers; [`DirectAnswer`] keeps the ones this build allows.
pub type MeshRelays = Arc<dyn Fn(&Core) -> Vec<String> + Send + Sync>;

/// [`DirectAddrs`] over lane P2-F's direct listener: `directaddrs.EncodeWithRelays(d.directCandidates(),
/// relays.Allowed(d.relayPlan().mesh()))`.
pub struct DirectAnswer {
    direct: Arc<Direct>,
    mesh_relays: MeshRelays,
}

impl std::fmt::Debug for DirectAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectAnswer").finish_non_exhaustive()
    }
}

impl DirectAnswer {
    pub fn new(direct: Arc<Direct>, mesh_relays: MeshRelays) -> Self {
        DirectAnswer {
            direct,
            mesh_relays,
        }
    }
}

impl DirectAddrs for DirectAnswer {
    fn answer<'a>(&'a self, core: &'a Core) -> BoxFuture<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            let relays = allowed_relays(core.channel(), &(self.mesh_relays)(core));
            self.direct
                .addrs_answer(core, &relays)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

impl Clients {
    /// The listing of `key` on the current goat2 registration, if the key is neither a member nor a revoked member.
    fn addrs_listed(&self, reg: Option<&str>, key: &str) -> Option<String> {
        if member_or_revoked(&self.core.view(), key) {
            return None;
        }
        match reg {
            Some(reg) => self.regs.listed(reg, key).map(|_| reg.to_owned()),
            None => match self.regs.holder(CLIENTS_SERVICE, key) {
                Holder::Goat2(r) if r.listed.is_some() => Some(r.id),
                _ => None,
            },
        }
    }

    /// `admitAddrs`: the decision on an `addrs` ask before message 2.
    pub fn admit_addrs(&self, remote: &[u8; 32], conn: &BoxConn) -> Result<AddrsTicket, Refusal> {
        let key = encode_b64url(remote);
        let reg = self.addrs_listed(None, &key).ok_or(Refusal::Code(0))?;
        let (relay, _) = path_of(conn);
        let slot = self
            .slots
            .reserve(&relay, &key)
            .ok_or(Refusal::Code(close_code::CAPS))?;
        Ok(AddrsTicket { reg, _slot: slot })
    }

    /// `serveAddrs`: after the key confirmation, the checks again, then the record and a 1000 close (4404 when the
    /// record cannot be made). The slot returns when the ticket drops, after the close.
    pub(crate) async fn serve_addrs(&self, session: Arc<Secure>, ticket: Option<Ticket>) {
        let Some(t) = ticket.and_then(|t| t.downcast::<AddrsTicket>().ok()) else {
            session.close(close_code::NOT_ADMITTED).await;
            return;
        };
        let (Some(direct), Some(_)) = (
            self.addrs.as_ref(),
            self.addrs_listed(Some(&t.reg), &session.remote_b64()),
        ) else {
            session.close(close_code::NOT_ADMITTED).await;
            return;
        };
        match direct.answer(&self.core).await {
            Ok(rec) => {
                if session.send(&rec).await.is_ok() {
                    session.close(close_code::NORMAL).await;
                }
            }
            Err(e) => {
                self.core.log(&format!("addrs: {e}"));
                session.close(close_code::OFFLINE).await;
            }
        }
        drop(t);
    }
}
