//! The traffic window: stream bytes of the last 24 hours per member and path, from the TCP sessions this node accepts
//! (metered at the session, `meterAccepted`) and from the `traffic.report` lines of this machine's `pipe` and
//! `forward` sessions, grouped for `ls` (`trafficTotals`).
//!
//! A path is counted by name only when it is one of this node's: its relays and the direct listener's label; any other
//! path counts as "" (other relays), so the keys a client can create are bounded by the view and the relay list, and
//! the window's cap bounds them again. `traffic.report` is P2-B's control op (`membership`); it calls
//! [`TrafficBook::report`] with the request line and answers `{"t":"counted"}` or the error's text.
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/traffic.go`.

use std::collections::HashMap;
use std::sync::{Arc, RwLock, Weak};
use std::time::UNIX_EPOCH;

use goat2_pen_net::clock::SharedClock;
use goat2_pen_net::direct::DIRECT_LABEL;
use goat2_pen_net::traffic::{ErrFull, Window, add_sat};
use goat2_pen_proto::control::reply::{MemberTraffic, RelayTraffic};
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::strictjson::{self, Value};

use crate::runtime::Core;
use crate::runtime::ports::{TrafficSource, TrafficTotals};

/// The largest `in` or `out` one report carries: 2^53-1, exact as a JSON number anywhere.
pub const MAX_TRAFFIC_COUNT: u64 = (1 << 53) - 1;
/// The longest `relay` a report may name, in bytes.
pub const MAX_TRAFFIC_RELAY: usize = 512;

const REPORT_NAMES: &[&str] = &["op", "node", "relay", "in", "out"];

/// Why a `traffic.report` was refused; it changed nothing. `Display` is Go's error text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReportError {
    #[error("bad traffic report")]
    Bad,
    #[error("not a member of this node's mesh")]
    NotMember,
    #[error("{0}")]
    Full(#[from] ErrFull),
}

/// The paths a lane counts by name besides the configured relays (P2-C's mesh and fallback relays).
pub type PathsFn = Arc<dyn Fn(&Core) -> Vec<String> + Send + Sync>;

/// One report line, every member set (`TrafficReport`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Report {
    node: String,
    relay: String,
    r#in: u64,
    out: u64,
}

/// `strictjson.Unmarshal` into `TrafficReport` plus `everyMemberSet`: exact names, each once, none null, the right
/// types.
fn parse_report(line: &[u8]) -> Option<Report> {
    let v = strictjson::unmarshal_exact(line, REPORT_NAMES).ok()?;
    let Value::Object(members) = &v else {
        return None;
    };
    if members.len() != REPORT_NAMES.len() || members.iter().any(|(_, m)| *m == Value::Null) {
        return None;
    }
    let get = |k: &str| members.iter().find(|(n, _)| n == k).map(|(_, m)| m);
    let string = |k: &str| match get(k) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    string("op")?;
    Some(Report {
        node: string("node")?,
        relay: string("relay")?,
        r#in: get("in")?.as_u64()?,
        out: get("out")?.as_u64()?,
    })
}

/// The window and its paths.
pub struct TrafficBook {
    window: Window,
    core: RwLock<Weak<Core>>,
    extra: RwLock<Option<PathsFn>>,
}

impl std::fmt::Debug for TrafficBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrafficBook")
            .field("entries", &self.window.len())
            .finish_non_exhaustive()
    }
}

impl TrafficBook {
    /// An empty window on `clock`.
    pub fn new(clock: SharedClock) -> Self {
        Self {
            window: Window::new(clock),
            core: RwLock::new(Weak::new()),
            extra: RwLock::new(None),
        }
    }

    pub(crate) fn bind(&self, core: &Arc<Core>) {
        *self.core.write().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(core);
    }

    /// Counts more paths by name (P2-C's relay plan).
    pub fn set_paths(&self, f: PathsFn) {
        *self.extra.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    /// Adds bytes with `member` (a node id) over `path`, as given.
    pub fn add(&self, member: &str, path: &str, r#in: u64, out: u64) -> Result<(), ErrFull> {
        self.window.add(member, path, r#in, out)
    }

    /// The paths counted by name (`trafficPaths`): the configured relays, the extra paths and `direct`.
    pub fn paths(&self, core: &Core) -> Vec<String> {
        let mut p = core.config().relay_list();
        let extra = self.extra.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(f) = extra {
            p.extend(f(core));
        }
        p.push(DIRECT_LABEL.to_owned());
        p
    }

    /// One `traffic.report` line (`reportTraffic`): only a current or revoked member is counted, and an unknown path
    /// counts as "".
    pub fn report(&self, core: &Core, line: &[u8]) -> Result<(), ReportError> {
        let r = parse_report(line).ok_or(ReportError::Bad)?;
        if r.r#in > MAX_TRAFFIC_COUNT
            || r.out > MAX_TRAFFIC_COUNT
            || r.relay.len() > MAX_TRAFFIC_RELAY
            || !valid_node_id(&r.node)
        {
            return Err(ReportError::Bad);
        }
        let v = core.view();
        if v.member_by_node_id(&r.node).is_none() && v.revoked_by_node_id(&r.node).is_none() {
            return Err(ReportError::NotMember);
        }
        let path = if self.paths(core).contains(&r.relay) {
            r.relay
        } else {
            String::new()
        };
        self.window.add(&r.node, &path, r.r#in, r.out)?;
        Ok(())
    }

    /// The window grouped by member and by path (`trafficTotals`); a path no longer counted by name shows as "".
    pub fn totals(&self, core: &Core) -> TrafficTotals {
        let totals = self.window.totals();
        if totals.is_empty() {
            return TrafficTotals::default();
        }
        let listed = self.paths(core);
        let mut members: HashMap<String, MemberTraffic> = HashMap::new();
        let mut relays = Vec::new();
        for t in totals {
            let url = if listed.contains(&t.relay) {
                t.relay
            } else {
                String::new()
            };
            let m = members.entry(t.member).or_default();
            m.bytes_in = add_sat(m.bytes_in, t.r#in);
            m.bytes_out = add_sat(m.bytes_out, t.out);
            add_relay(&mut m.relays, &url, t.r#in, t.out);
            add_relay(&mut relays, &url, t.r#in, t.out);
        }
        for m in members.values_mut() {
            m.relays.sort_by(|a, b| a.url.cmp(&b.url));
        }
        relays.sort_by(|a, b| a.url.cmp(&b.url));
        let since = self
            .window
            .since()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        TrafficTotals {
            members,
            relays,
            since,
        }
    }
}

fn add_relay(rs: &mut Vec<RelayTraffic>, url: &str, r#in: u64, out: u64) {
    if let Some(r) = rs.iter_mut().find(|r| r.url == url) {
        r.bytes_in = add_sat(r.bytes_in, r#in);
        r.bytes_out = add_sat(r.bytes_out, out);
        return;
    }
    rs.push(RelayTraffic {
        url: url.to_owned(),
        bytes_in: r#in,
        bytes_out: out,
    });
}

impl TrafficSource for TrafficBook {
    fn totals(&self) -> TrafficTotals {
        let core = self
            .core
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .upgrade();
        core.map(|c| TrafficBook::totals(self, &c))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_needs_every_member_once_and_typed() {
        let ok = br#"{"op":"traffic.report","node":"n","relay":"r","in":1,"out":2}"#;
        assert_eq!(
            parse_report(ok),
            Some(Report {
                node: "n".into(),
                relay: "r".into(),
                r#in: 1,
                out: 2
            })
        );
        for bad in [
            &br#"{"op":"traffic.report","node":"n","relay":"r","in":1}"#[..],
            br#"{"op":"traffic.report","node":"n","relay":"r","in":1,"out":null}"#,
            br#"{"op":"traffic.report","node":"n","relay":"r","in":1,"out":2,"x":1}"#,
            br#"{"op":"traffic.report","node":"n","relay":"r","in":1,"in":1,"out":2}"#,
            br#"{"op":"traffic.report","Node":"n","relay":"r","in":1,"out":2}"#,
            br#"{"op":"traffic.report","node":"n","relay":"r","in":-1,"out":2}"#,
            br#"{"op":"traffic.report","node":"n","relay":"r","in":1.5,"out":2}"#,
            br#"{"op":"traffic.report","node":"n","relay":"r","in":"1","out":2}"#,
            br#"{"op":"traffic.report","node":1,"relay":"r","in":1,"out":2}"#,
        ] {
            assert_eq!(parse_report(bad), None, "{}", String::from_utf8_lossy(bad));
        }
    }
}
