//! `/entitlement/observe`: cumulative counts of sockets that came without an entitlement, admitted (on a relay that
//! takes entitlements but does not require them) or refused (on one that requires them). The traffic log's relay line
//! carries the same snapshot.
//!
//! Ports: `pen/internal/relayserver/observe.go` (`reasonEntitlementRequired` is
//! [`crate::policy::admission::REASON_ENTITLEMENT_REQUIRED`]).

use std::sync::atomic::{AtomicU64, Ordering};

use goat2_pen_proto::strictjson::Value;
use hyper::{Method, Request, Response};

use crate::hooks::Role;
use crate::policy::Policy;
use crate::policy::gojson;
use crate::policy::http::Reply;
use crate::service::Body;

/// `EntitlementObserveSnapshot`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObserveSnapshot {
    pub admitted_uplinks: u64,
    pub admitted_clients: u64,
    pub admitted_tunnels: u64,
    pub refused_uplinks: u64,
    pub refused_clients: u64,
    pub refused_tunnels: u64,
}

impl ObserveSnapshot {
    /// `json.Marshal` of the snapshot.
    pub fn to_json(&self) -> Value {
        Value::Object(vec![
            ("admittedUplinks".into(), Value::int(self.admitted_uplinks)),
            ("admittedClients".into(), Value::int(self.admitted_clients)),
            ("admittedTunnels".into(), Value::int(self.admitted_tunnels)),
            ("refusedUplinks".into(), Value::int(self.refused_uplinks)),
            ("refusedClients".into(), Value::int(self.refused_clients)),
            ("refusedTunnels".into(), Value::int(self.refused_tunnels)),
        ])
    }
}

/// The counters (`entitlementCounters`).
#[derive(Debug, Default)]
pub struct EntitlementCounters {
    c: [AtomicU64; 6],
}

impl EntitlementCounters {
    /// `countEntitlement`: one more socket of `role`. The core also starts the traffic log here, as Go's
    /// `countEntitlement` does (`trafficStart`).
    pub fn count(&self, role: Role, admitted: bool) {
        let i = match role {
            Role::Node => 0,
            Role::Client => 1,
            Role::Tunnel => 2,
        } + if admitted { 0 } else { 3 };
        self.c[i].fetch_add(1, Ordering::Relaxed);
    }

    /// `EntitlementObserve`.
    pub fn snapshot(&self) -> ObserveSnapshot {
        let l = |i: usize| self.c[i].load(Ordering::Relaxed);
        ObserveSnapshot {
            admitted_uplinks: l(0),
            admitted_clients: l(1),
            admitted_tunnels: l(2),
            refused_uplinks: l(3),
            refused_clients: l(4),
            refused_tunnels: l(5),
        }
    }

    /// `GET /entitlement/observe` (admin listener only; `handleEntitlementObserve`).
    pub fn handle<B>(&self, policy: &Policy, req: &Request<B>) -> Response<Body> {
        if let Err(r) = policy.authorize_admin(req.headers()) {
            return *r;
        }
        if req.method() != Method::GET {
            return Reply::new().error(405, "method not allowed");
        }
        Reply::new().json(200, Some(gojson::encode_line(&self.snapshot().to_json())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_by_role_and_outcome() {
        let c = EntitlementCounters::default();
        c.count(Role::Node, true);
        c.count(Role::Tunnel, false);
        c.count(Role::Tunnel, false);
        let s = c.snapshot();
        assert_eq!(
            (s.admitted_uplinks, s.refused_tunnels, s.refused_clients),
            (1, 2, 0)
        );
        assert_eq!(
            String::from_utf8(gojson::marshal(&s.to_json())).unwrap(),
            r#"{"admittedUplinks":1,"admittedClients":0,"admittedTunnels":0,"refusedUplinks":0,"refusedClients":0,"refusedTunnels":2}"#
        );
    }
}
