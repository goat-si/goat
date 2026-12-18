//! This lane's halves of P2-D's admission paths ([`crate::sessions::Desk`]): a non-member's kind 0x01 session
//! (`DeskPath::Client`), a service pairing (`DeskPath::ServicePair`), an account phone admission
//! (`DeskPath::AccountPhone`) and a member's room key exchange (`DeskPath::AccountRoomKey`), and the revocation cache as
//! an admission signal ([`RevocationSignals`]).
//!
//! Owner: lane P2-H (phones and browsers). Ports the client branches of `handleOpen`'s admission closure
//! (`pen/internal/daemon/accept.go:109-147`), the revocation check of `Daemon.admit` (`accept.go:51-58`) and the
//! dispatch of `accept.go:190-232` for these paths.

use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::Link as _;
use goat2_pen_proto::wire::close_code;

use super::Clients;
use crate::runtime::Core;
use crate::sessions::{Decision, Desk, DeskPath, Offer, Served, Signals};

/// The paths this lane serves.
pub const DESK_PATHS: [DeskPath; 4] = [
    DeskPath::Client,
    DeskPath::ServicePair,
    DeskPath::AccountPhone,
    DeskPath::AccountRoomKey,
];

/// One of this lane's desks. It holds the lane weakly: P2-D's sessions outlive no daemon, and the lane outlives every
/// session it admitted.
pub struct ClientsDesk {
    pub(crate) clients: Weak<Clients>,
    pub(crate) path: DeskPath,
}

impl std::fmt::Debug for ClientsDesk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientsDesk")
            .field("path", &self.path)
            .finish()
    }
}

impl Desk for ClientsDesk {
    fn admit(&self, _core: &Arc<Core>, offer: &Offer<'_>) -> Decision {
        let Some(c) = self.clients.upgrade() else {
            return Decision::Refuse {
                code: close_code::OFFLINE,
            };
        };
        match self.path {
            DeskPath::Client => match c.admit_client(offer.remote, offer.payload, offer.conn) {
                Ok(t) => Decision::Admit {
                    psk: None,
                    ticket: Some(Box::new(t)),
                },
                Err(r) => r.decision(),
            },
            DeskPath::ServicePair => match c.admit_pairing(offer.remote, offer.payload, offer.conn)
            {
                Ok((t, psk)) => Decision::Admit {
                    psk: Some(zeroize::Zeroizing::new(psk.to_vec())),
                    ticket: Some(Box::new(t)),
                },
                Err(r) => r.decision(),
            },
            // The route already checked the stream, the name's length (account-phone) and that the member is not
            // revoked (room key), as Go's `admit` does.
            DeskPath::AccountPhone | DeskPath::AccountRoomKey => Decision::Admit {
                psk: None,
                ticket: None,
            },
            DeskPath::Addrs => match c.admit_addrs(offer.remote, offer.conn) {
                Ok(t) => Decision::Admit {
                    psk: None,
                    ticket: Some(Box::new(t)),
                },
                Err(r) => r.decision(),
            },
            _ => Decision::Refuse { code: 0 },
        }
    }

    fn serve(&self, _core: Arc<Core>, served: Served) -> BoxFuture<'static, ()> {
        let (clients, path) = (self.clients.upgrade(), self.path);
        Box::pin(async move {
            let Some(c) = clients else {
                served.session.close(close_code::OFFLINE).await;
                return;
            };
            match path {
                DeskPath::Client | DeskPath::ServicePair => c.serve_admitted(served).await,
                DeskPath::AccountPhone => c.serve_account_phone(served.session).await,
                DeskPath::AccountRoomKey => c.serve_room_key(served.session).await,
                DeskPath::Addrs => c.serve_addrs(served.session, served.ticket).await,
                _ => served.session.close(close_code::NOT_ADMITTED).await,
            }
        })
    }
}

/// The revocation cache and the registrations' lists as admission signals.
pub struct RevocationSignals(pub(crate) Weak<Clients>);

impl std::fmt::Debug for RevocationSignals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RevocationSignals")
    }
}

impl Signals for RevocationSignals {
    fn member_revoked(&self, node_id: &str) -> bool {
        self.0
            .upgrade()
            .is_some_and(|c| c.revocations.cache.is_revoked("", "", node_id, None))
    }

    fn listed_anywhere(&self, noise_b64: &str) -> bool {
        self.0
            .upgrade()
            .is_some_and(|c| c.regs.listed_anywhere(noise_b64))
    }
}
