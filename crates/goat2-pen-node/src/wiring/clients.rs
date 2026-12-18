//! The clients lane (P2-H) connected to services (P2-E), sessions (P2-D), discovery (P2-F) and accounts (P2-G): P2-H Open
//! Gap 1, P2-G hand-offs 2 and 5, the `addrs` desk and the service invite's direct candidates.
//!
//! The integrator calls, in this order:
//!
//! 1. [`direct_candidates`] into `ServicesConfig::direct_candidates` before the services lane is built (a service
//!    invite answers where a phone may dial this node, `clientops.go:478-483`);
//! 2. [`clients_config`] to build the `ClientsLane`'s config from the shared state: the live registrations, the
//!    late-bound account port, the sessions (desks, member kicks), the paths to a member and the `addrs` answer;
//! 3. once the clients lane is installed and before the account lane is: [`connect_clients`] (the services lane's hook
//!    into this lane, and this lane as the account lane's `ClientHooks`);
//! 4. once the account lane is installed: [`connect_account`] (the late-bound port answers through the account).
//!
//! Owner: the P2-2b integrator (`P2-2b-wire`).

use std::sync::{Arc, Weak};

use goat2_pen_proto::mesh::view::Member;

use super::Shared;
use crate::account::{Account, AccountClients, Hooks};
use crate::clients::{
    AccountPort, Clients, ClientsConfig, DirectAnswer, MemberSessions, PeerPaths,
};
use crate::discovery::Direct;
use crate::links::Links;
use crate::runtime::Core;
use crate::services::{ClientEvents, DirectCandidates};
use crate::sessions::Paths;

/// `directCandidates` (`pen/internal/daemon/directaddrs.go:82-112`) for `ServicesConfig::direct_candidates`: lane
/// P2-F's listener's candidates, none once the listener is gone.
pub(crate) fn direct_candidates(direct: &Arc<Direct>) -> DirectCandidates {
    let direct = Arc::downgrade(direct);
    Arc::new(move |core: Arc<Core>| {
        let direct = direct.upgrade();
        Box::pin(async move {
            match direct {
                Some(d) => d.direct_candidates(&core).await,
                None => Vec::new(),
            }
        })
    })
}

/// Where this node reaches member `m`: its direct candidates (signed addrs, then mDNS, `directURLsForMember`), the
/// relay plan's mesh relays and its fallback (`relayPlan`), as the mesh push and the room key exchange race them
/// (`push.go:164`, `account_room_key.go:742-743`).
pub(crate) fn member_paths(shared: &Shared, core: &Core, m: &Member) -> Paths {
    let plan = shared.links.relay_plan(core);
    Paths {
        direct: shared.direct.direct_urls_for_member(core, m),
        relays: plan.mesh(),
        fallback: plan.fallback,
    }
}

/// The room key exchange's paths over the shared state (held weakly).
struct WiredPaths(Weak<Shared>);

impl PeerPaths for WiredPaths {
    fn paths(&self, core: &Core, m: &Member) -> Paths {
        self.0
            .upgrade()
            .map_or_else(|| Paths::configured(core), |s| member_paths(&s, core, m))
    }
}

/// The mesh relays of lane P2-C's relay plan (config.json's once the links are gone).
fn mesh_relays(links: Weak<Links>) -> crate::clients::MeshRelays {
    Arc::new(move |core: &Core| {
        links
            .upgrade()
            .map_or_else(|| core.config().relay_list(), |l| l.relay_plan(core).mesh())
    })
}

/// The clients lane's config over the shared state, keeping `base`'s own settings (temporary web loopback origins,
/// revocation bounds, the stream's idle bound) and replacing its ports; with the late-bound account port the
/// integrator binds in [`connect_account`].
pub(crate) fn clients_config(
    shared: &Arc<Shared>,
    base: ClientsConfig,
) -> (ClientsConfig, Arc<AccountClients>) {
    let account = AccountClients::new();
    let cfg = ClientsConfig {
        registrations: shared.services.client_registrations(),
        account: Arc::clone(&account) as Arc<dyn AccountPort>,
        sessions: Some(Arc::clone(&shared.sessions)),
        peer_paths: Arc::new(WiredPaths(Arc::downgrade(shared))),
        member_sessions: Arc::clone(&shared.sessions) as Arc<dyn MemberSessions>,
        direct_addrs: Some(Arc::new(DirectAnswer::new(
            Arc::clone(&shared.direct),
            mesh_relays(Arc::downgrade(&shared.links)),
        ))),
        ..base
    };
    (cfg, account)
}

/// Once the clients lane is installed, before the account lane's install: the services lane tells this lane about the
/// changes it made visible (list changes, a registration's end, the account deletion's revocation), and this lane is
/// the account lane's `ClientHooks`.
pub(crate) fn connect_clients(
    shared: &Shared,
    clients: &Arc<Clients>,
    hooks: &Hooks,
) -> Result<(), String> {
    let events: Weak<dyn ClientEvents> = Arc::downgrade(clients) as Weak<dyn ClientEvents>;
    shared.services.set_client_events(events)?;
    hooks.set_clients(clients.account_hooks())
}

/// Once the account lane is installed: the clients lane's account port answers through it.
pub(crate) fn connect_account(port: &AccountClients, account: &Arc<Account>) -> Result<(), String> {
    port.set(account)
}
