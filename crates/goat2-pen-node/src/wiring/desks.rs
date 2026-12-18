//! The desks the other lanes serve sessions through (P2-D's [`Desk`]), and the signals admission reads.
//!
//! - [`MeshDesk`]: a member's `mesh` stream, served by membership (P2-B's `serve_mesh`, with the session's deferred
//!   flag, `accept.go:265-284`).
//! - [`JoinDesk`]: a kind 0x03 `join` admitted with the invite's PSK and served by membership (`accept.go:67-74`,
//!   `serveJoin`).
//! - [`ServiceDesk`]: a member's `service` stream, delivered by services (P2-E's `serve_stream`) over the session
//!   metered into the traffic window (`serveService` over `meterAccepted`, `accept.go:220-232`,
//!   `traffic.go:105-113`).
//! - [`NodeSignals`]: `joiningOut` (membership) and `noteMemberRelay` (links) for admission.
//!
//! Owner: the P2-A integrator (`P2-2a-wire`).

use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{Link, close_code};
use goat2_pen_net::traffic::Metered;
use zeroize::Zeroizing;

use crate::links::Links;
use crate::membership::{Membership, serve_mesh_owned};
use crate::runtime::Core;
use crate::services::Services;
use crate::sessions::{Decision, Desk, Offer, Served, Signals, TrafficBook};

/// A member's `mesh` stream.
pub(super) struct MeshDesk(pub(super) Arc<Membership>);

impl Desk for MeshDesk {
    fn admit(&self, _core: &Arc<Core>, _offer: &Offer<'_>) -> Decision {
        // The route already admitted a member of this view (`admit`'s `mesh` case has no other condition).
        Decision::Admit {
            psk: None,
            ticket: None,
        }
    }

    fn serve(&self, _core: Arc<Core>, served: Served) -> BoxFuture<'static, ()> {
        let m = Arc::clone(&self.0);
        Box::pin(async move {
            let peer = *served.session.remote_static();
            let link: Arc<dyn Link> = served.session;
            serve_mesh_owned(m, link, peer, Some(served.deferred)).await;
        })
    }
}

/// A kind 0x03 `join`.
pub(super) struct JoinDesk(pub(super) Arc<Membership>);

impl Desk for JoinDesk {
    fn admit(&self, _core: &Arc<Core>, offer: &Offer<'_>) -> Decision {
        let Some(invite) = offer.payload.invite.as_deref() else {
            return Decision::Refuse { code: 0 };
        };
        match self.0.join_psk(invite, offer.remote) {
            Some(psk) => Decision::Admit {
                psk: Some(Zeroizing::new(psk.to_vec())),
                ticket: Some(Box::new(invite.to_owned())),
            },
            None => Decision::Refuse { code: 0 },
        }
    }

    fn serve(&self, _core: Arc<Core>, served: Served) -> BoxFuture<'static, ()> {
        let m = Arc::clone(&self.0);
        Box::pin(async move {
            let invite = served
                .ticket
                .and_then(|t| t.downcast::<String>().ok())
                .map(|b| *b);
            let session = served.session;
            match invite {
                Some(invite) => {
                    let remote = *session.remote_static();
                    m.serve_join(&*session, &remote, &invite).await;
                }
                None => session.close(close_code::NOT_ADMITTED).await,
            }
        })
    }
}

/// A member's `service` stream.
pub(super) struct ServiceDesk {
    pub(super) services: Arc<Services>,
    pub(super) traffic: Arc<TrafficBook>,
}

impl Desk for ServiceDesk {
    fn admit(&self, _core: &Arc<Core>, _offer: &Offer<'_>) -> Decision {
        // The route admitted a member asking for a valid service name; delivery decides the rest (4404, 4429).
        Decision::Admit {
            psk: None,
            ticket: None,
        }
    }

    fn serve(&self, core: Arc<Core>, served: Served) -> BoxFuture<'static, ()> {
        let (services, traffic) = (Arc::clone(&self.services), Arc::clone(&self.traffic));
        Box::pin(async move {
            let session = served.session;
            let name = session.payload().name.clone().unwrap_or_default();
            let remote = session.remote_b64();
            let member = core
                .view()
                .member_by_noise(&remote)
                .map(|m| m.node_id.clone());
            let Some(node) = member else {
                services
                    .serve_stream(&core, &name, &remote, session as Arc<dyn Link>)
                    .await;
                return;
            };
            let path = served.relay;
            let metered = Arc::new(Metered::new(
                Arc::clone(&session),
                Arc::new(move |i, o| {
                    let _ = traffic.add(&node, &path, i, o);
                }),
            ));
            services
                .serve_stream(&core, &name, &remote, Arc::clone(&metered) as Arc<dyn Link>)
                .await;
            // A send that completed as the delivery ended is counted once its call returns.
            metered.settle().await;
        })
    }
}

/// What admission reads from membership and links.
pub(super) struct NodeSignals {
    pub(super) membership: Weak<Membership>,
    pub(super) links: Weak<Links>,
}

impl Signals for NodeSignals {
    fn joining_out(&self) -> bool {
        self.membership.upgrade().is_some_and(|m| m.joining_out())
    }

    fn member_session_on(&self, relay: &str) {
        if let Some(l) = self.links.upgrade() {
            l.note_member_relay(relay);
        }
    }
}
