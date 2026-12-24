//! Wiring adapters connecting [`super::server::Core`] to P3-C (`SocketKicks`, `MeterState`, `Traffic`), P3-D
//! (`RelayFactory`, `EntitlementGate`, `AccountRoomHost`), and `serve::LogSink`.

use std::io::{self, Write};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use hyper::http::request::Parts;

use super::http::header_get;
use super::server::{Core, HandlerGuard, Relay, Wiring};
use crate::accounting::meter::{Account, MeterBook, account_billing_key};
use crate::accounting::quota::{QuotaAccount, QuotaBook};
use crate::accounting::{Meter, Quota};
use crate::budget::Budget;
use crate::contract::Limits;
use crate::error::Error;
use crate::extensions::account_room::{
    AccountRoomHost, QueueBudget, RoomMeter, RoomQuota, SocketSlot,
};
use crate::extensions::{EntitlementGate, EntitlementRefusal, Grant};
use crate::policy::GoTime;
use crate::policy::entitlement::{
    DEFAULT_ENTITLEMENT_SKEW, Entitlement, EntitlementError, extract_entitlement_token,
};
use crate::policy::proxy::client_source_key;
use crate::policy::revocation::RevocationError;
use crate::policy::sockets::{EntitlementMatch, SocketKicks, SocketMatch, SocketView};
use crate::policy::verifier::{EntitlementVerifier, KeyLookup};
use crate::serve::meter::MeterState;
use crate::serve::server::{BuiltRelay, RelayFactory, RelayParts};
use crate::serve::{LogSink, TrafficWriter};
use crate::service::Peer;

/// Concrete [`RelayFactory`] building a full [`Relay`] backed by P3-A (`Room`/`Transport`/`Budget`),
/// P3-B (`tunnel`), P3-C (`policy`/`accounting`), and P3-D (`serve`/`extensions`).
#[derive(Clone, Copy, Debug, Default)]
pub struct CoreRelayFactory;

impl RelayFactory for CoreRelayFactory {
    fn build(&self, parts: RelayParts) -> Result<BuiltRelay, Error> {
        let entitlements = parts.entitlements.map(|e| {
            let keys = Arc::clone(&e.keys);
            let lookup: KeyLookup = Arc::new(move |kid: &str| keys.lookup(kid).map(|k| k.to_vec()));
            Arc::new(EntitlementVerifier {
                lookup: Some(lookup),
                issuer: e.issuer,
                expected_audience: e.expected_audience,
                expected_room: e.expected_room,
                ..EntitlementVerifier::default()
            })
        });
        let relay = Relay::new(
            parts.config,
            Wiring {
                hooks: parts.hooks,
                memory_pressure: Some(parts.memory),
                entitlements,
                push: parts.push,
                traffic_log: parts.traffic_log,
                traffic_writer: parts.traffic_writer,
                ..Wiring::default()
            },
        )?;
        let admission = Arc::new(relay.admission());
        let meter = Arc::new(relay.meter_state());
        let webhooks = relay.webhook_listener()?;
        Ok(BuiltRelay {
            webhooks,
            service: Arc::new(relay),
            admission,
            meter: Some(meter),
        })
    }
}

/// [`MeterState`] adapter backed directly by P3-C's [`MeterBook`].
#[derive(Clone)]
pub struct CoreMeterState {
    meter: Arc<MeterBook>,
}

impl CoreMeterState {
    pub(crate) fn new(meter: Arc<MeterBook>) -> Self {
        CoreMeterState { meter }
    }
}

impl MeterState for CoreMeterState {
    fn restore(&self, saved: &[u8]) -> Result<(), String> {
        self.meter.restore_meter(saved)
    }

    fn take_change(&self) -> bool {
        self.meter.take_change()
    }

    fn mark_changed(&self) {
        self.meter.mark_changed();
    }

    fn write(&self, out: &mut dyn Write) -> io::Result<()> {
        self.meter.write_meter(out)
    }
}

/// Adapts a fallible [`TrafficWriter`] directly into an [`io::Write`] for [`crate::accounting::Traffic::start`],
/// propagating real I/O errors so `linesDropped` and summary retries behave as in Go.
pub(crate) struct FnTrafficWriter {
    writer: TrafficWriter,
}

impl FnTrafficWriter {
    pub(crate) fn new(writer: TrafficWriter) -> Self {
        FnTrafficWriter { writer }
    }
}

impl Write for FnTrafficWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        (self.writer)(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Adapts a line-oriented [`LogSink`] into an [`io::Write`] for [`crate::accounting::Traffic::start`].
pub(crate) struct LogSinkWriter {
    sink: LogSink,
    buf: Vec<u8>,
}

impl LogSinkWriter {
    pub(crate) fn new(sink: LogSink) -> Self {
        LogSinkWriter {
            sink,
            buf: Vec::new(),
        }
    }

    fn drain_lines(&mut self) {
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&self.buf[..pos]);
            (self.sink)(&line);
            self.buf.drain(..=pos);
        }
    }
}

impl Write for LogSinkWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        self.drain_lines();
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain_lines();
        if !self.buf.is_empty() {
            let line = String::from_utf8_lossy(&self.buf);
            (self.sink)(&line);
            self.buf.clear();
        }
        Ok(())
    }
}

impl Drop for LogSinkWriter {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

/// Reconstructs the policy fields of an [`Entitlement`] from a non-`Entitlement` [`Grant`] fallback.
fn ent_from_grant(g: &dyn Grant) -> Entitlement {
    let mut scopes = Vec::new();
    if g.is_unmetered() {
        scopes.push("unmetered".to_owned());
    }
    Entitlement {
        account_id: g.account_id().to_owned(),
        node_id: g.node_id().to_owned(),
        jti: g.jti().to_owned(),
        issued_at: g.issued_at(),
        expires_at: g.expires_at(),
        cap_bytes: g.cap_bytes(),
        control_rate: g.control_rate(),
        control_burst: g.control_burst(),
        max_rate_bytes_per_sec: g.effective_rate_bytes_per_sec(),
        relay_allowed: g.can_relay(),
        scopes,
        ..Entitlement::default()
    }
}

impl SocketKicks for Core {
    fn kick_sockets(&self, code: u16, matches: &SocketMatch<'_>) -> usize {
        self.kick_matching_sockets(code, matches)
    }

    fn kick_entitlements(&self, matches: &EntitlementMatch<'_>) -> usize {
        self.kick_matching_entitlements(matches)
    }

    fn has_competing_owner_socket(&self, account_id: &str, lineage_id: &str) -> bool {
        self.has_competing_owner(account_id, lineage_id)
    }

    fn erase_push_account(&self, account_id: &str) -> Result<(), RevocationError> {
        let Some(push) = &self.push else {
            return Ok(());
        };
        let erase = || push.erase_account(account_id);
        // It waits for the disk: leave the async worker first where the runtime has others to run its tasks.
        let erased = match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
            Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(erase),
            _ => erase(),
        };
        erased.map_err(|_| RevocationError::PushErase)
    }
}

impl EntitlementGate for Core {
    fn configured(&self) -> bool {
        self.policy().entitlements().is_some()
    }

    fn token(&self, req: &Parts) -> String {
        let tok = extract_entitlement_token(&req.headers);
        String::from_utf8_lossy(&tok).into_owned()
    }

    fn verify(
        &self,
        req: &Parts,
        peer: Peer,
        token: &str,
    ) -> Result<Arc<dyn Grant>, EntitlementRefusal> {
        let origin = self.request_origin(req, peer);
        match self
            .policy()
            .verify_entitlement_token_for(token.as_bytes(), &origin)
        {
            Ok(ent) => Ok(Arc::new(ent)),
            Err(EntitlementError::Revoked) => Err(EntitlementRefusal::Revoked),
            Err(_) => Err(EntitlementRefusal::Invalid),
        }
    }

    fn multi_tenant(&self) -> bool {
        self.policy().multi_tenant_entitlement()
    }

    fn is_revoked(&self, grant: &dyn Grant) -> bool {
        let Some(v) = self.policy().entitlements() else {
            return false;
        };
        let now = self.policy().entitlement_now();
        match grant.as_entitlement() {
            Some(ent) => v.is_revoked_at(ent, now),
            None => v.is_revoked_at(&ent_from_grant(grant), now),
        }
    }

    fn now(&self) -> SystemTime {
        match self.policy().entitlements().and_then(|v| v.now.as_ref()) {
            Some(c) => c.now(),
            None => self.clock().now(),
        }
    }

    fn skew(&self) -> Duration {
        self.policy()
            .entitlements()
            .map_or(DEFAULT_ENTITLEMENT_SKEW, |v| v.skew())
    }

    fn source_key(&self, req: &Parts, peer: Peer) -> String {
        client_source_key(self.policy().config(), peer.remote, &req.headers)
    }

    fn request_origin(&self, req: &Parts, peer: Peer) -> String {
        let host = req
            .uri
            .authority()
            .map(|a| a.as_str().to_owned())
            .unwrap_or_else(|| header_get(&req.headers, "host").to_owned());
        self.request_origin_for_host(&host, peer.tls)
    }
}

struct CoreQueueBudget(Budget);

impl QueueBudget for CoreQueueBudget {
    fn try_charge(&self, n: usize) -> bool {
        self.0.try_queue(n)
    }

    fn release(&self, n: usize) {
        self.0.release(n);
    }
}

struct CoreSocketSlot {
    core: Arc<Core>,
    source_key: String,
    budget: Arc<CoreQueueBudget>,
    _handler: HandlerGuard,
}

impl SocketSlot for CoreSocketSlot {
    fn budget(&self) -> Arc<dyn QueueBudget> {
        Arc::clone(&self.budget) as Arc<dyn QueueBudget>
    }
}

impl Drop for CoreSocketSlot {
    fn drop(&mut self) {
        self.core.unreserve_account_room(&self.source_key);
    }
}

struct CoreRoomMeter {
    core: Arc<Core>,
    meter: Arc<MeterBook>,
    base: Meter,
    key: String,
    acct: Arc<Account>,
}

impl RoomMeter for CoreRoomMeter {
    fn charge(&self, n: u64) -> bool {
        if n == 0 {
            return true;
        }
        let now = GoTime::from_system(self.core.clock().now());
        if !self.acct.fits(now, n, true, self.base) {
            self.core.over_cap_siblings_for(&self.acct, None);
            return false;
        }
        let (reached, _) = self.acct.charge(now, n, true, false, self.base);
        self.meter.mark_changed();
        if reached {
            self.core.over_cap_siblings_for(&self.acct, None);
        }
        true
    }
}

impl Drop for CoreRoomMeter {
    fn drop(&mut self) {
        self.meter.drop_account(&self.key, None, &self.acct);
    }
}

struct CoreRoomQuota {
    core: Arc<Core>,
    quota: Arc<QuotaBook>,
    base: Quota,
    acct: Arc<QuotaAccount>,
}

impl RoomQuota for CoreRoomQuota {
    fn allow_frame(&self, len: usize) -> bool {
        let now = GoTime::from_system(self.core.clock().now());
        self.acct.allow_frame(now, len, self.base)
    }
}

impl Drop for CoreRoomQuota {
    fn drop(&mut self) {
        self.quota.release(&self.acct);
    }
}

impl AccountRoomHost for Core {
    fn limits(&self) -> Limits {
        self.limits()
    }

    fn reserve(&self, source_key: &str) -> Option<Box<dyn SocketSlot>> {
        let (core, budget, handler) = self.reserve_account_room(source_key)?;
        Some(Box::new(CoreSocketSlot {
            core,
            source_key: source_key.to_owned(),
            budget: Arc::new(CoreQueueBudget(budget)),
            _handler: handler,
        }))
    }

    fn attach_meter(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomMeter>> {
        if !self.meter().metering() && grant.cap_bytes() == 0 {
            return None;
        }
        let key = account_billing_key(account_id);
        let acct = self.meter().account(&key, None)?;
        let now = GoTime::from_system(self.clock().now());
        match grant.as_entitlement() {
            Some(ent) => acct.apply_entitlement(ent, now, self.meter_cfg()),
            None => acct.apply_entitlement(&ent_from_grant(grant), now, self.meter_cfg()),
        }
        Some(Box::new(CoreRoomMeter {
            core: self.self_arc()?,
            meter: Arc::clone(self.meter()),
            base: self.meter_cfg(),
            key,
            acct,
        }))
    }

    fn attach_quota(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomQuota>> {
        if !self.quota().enabled() && grant.effective_rate_bytes_per_sec() <= 0.0 {
            return None;
        }
        let key = account_billing_key(account_id);
        let acct = self.quota().acquire(&key);
        let now = GoTime::from_system(self.clock().now());
        match grant.as_entitlement() {
            Some(ent) => acct.apply_entitlement(Some(ent), now, self.quota_cfg()),
            None => acct.apply_entitlement(Some(&ent_from_grant(grant)), now, self.quota_cfg()),
        }
        Some(Box::new(CoreRoomQuota {
            core: self.self_arc()?,
            quota: Arc::clone(self.quota()),
            base: self.quota_cfg(),
            acct,
        }))
    }
}

pub(crate) fn match_view(
    uplink: bool,
    node_id: &str,
    jwt: &crate::policy::admission::SocketJwt,
    owner_lineage_id: &str,
    ent: Option<&Entitlement>,
    matches: &SocketMatch<'_>,
) -> bool {
    let view = SocketView {
        uplink,
        node_id,
        jwt_jti: &jwt.jti,
        jwt_sub: &jwt.sub,
        jwt_iat: jwt.iat,
        ent,
        owner_account_id: &jwt.owner_account_id,
        owner_lineage_id,
    };
    matches(&view)
}
