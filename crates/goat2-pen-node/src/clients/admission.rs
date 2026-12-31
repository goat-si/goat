//! Client admission (`clients.go:122-363` and `temp_web.go:206-334`): the decision on a non-member's kind 0x01
//! session and on a service-pair handshake before message 2, and the registration and commit of a confirmed one.
//!
//! The order of Go's `admitClient`: a payload carrying both an `assertion` and a `tempWebGrant` is refused plainly
//! (4401) before anything else; then the stream and name, a member's or revoked member's key, the goat2 registration
//! (none live: the explained `unregistered`); a listed key (a grant beside it refused) takes a phone slot; otherwise a
//! grant goes through every temporary web check, an assertion through the same-account check, and a key with neither
//! is the explained `unlisted` only when the program vouched for the list it applied. A refusal for want of a phone slot
//! is 4429, never 4401.
//!
//! Owner: lane P2-H (phones and browsers).

use std::sync::Arc;

use goat2_pen_net::conn::BoxConn;
use goat2_pen_proto::control::holder::CLIENTS_SERVICE;
use goat2_pen_proto::identity::{encode_b64url, valid_service_name};
use goat2_pen_proto::login::{Assertion, TempWebGrantV1};
use goat2_pen_proto::noise::{
    ClientCredential, REFUSED_UNLISTED, REFUSED_UNREGISTERED, SessionPayload, pair_sas,
};
use goat2_pen_proto::tokens::service::{
    client_identity_line, decode_key32, pairing_identity_line, valid_id, valid_invite_id,
};
use goat2_pen_proto::tokens::tempweb::{
    TempWebIdentity, temp_web_identity_line, valid_temp_web_id, valid_temp_web_origin,
};
use goat2_pen_proto::wire::close_code;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

use super::Clients;
use super::grant::{self, MAX_IDLE_MS, MAX_TTL_MS, MIN_IDLE_MS, MIN_TTL_MS, TEMP_WEB_SCOPE};
use super::live::{ClientLive, Kind};
use super::ports::Holder;
use super::slots::{Budget, Slot, path_of};
use crate::services::DeliveryError;
use crate::services::deliver::cause;
use crate::sessions::Decision;

/// A phone slot held by a client session.
pub type ClientSlot = Slot<Arc<ClientLive>>;

/// What an admitted client or pairing handshake keeps until its session is served (dropped unused when the handshake
/// fails: the slot returns and the handshake leaves the book).
pub struct ClientTicket {
    pub(crate) clients: Arc<Clients>,
    pub(crate) reg: String,
    pub(crate) hs: u64,
    pub(crate) slot: Option<ClientSlot>,
    pub(crate) kind: Kind,
    /// The account reset generation it was admitted under.
    pub(crate) epoch: u64,
    /// The slot was taken past a cap: a session of the key makes way once the handshake is confirmed.
    pub(crate) roam: bool,
}

impl std::fmt::Debug for ClientTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientTicket")
            .field("reg", &self.reg)
            .field("roam", &self.roam)
            .finish_non_exhaustive()
    }
}

impl Drop for ClientTicket {
    fn drop(&mut self) {
        // The slot returns before the handshake's waiters wake (Go releases it before `leaveHandshake`).
        self.slot.take();
        self.clients.live.leave(self.hs);
    }
}

/// An admission refusal, as the responder answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Closed with this code (0 is 4401).
    Code(u16),
    /// The explained 4401 a phone that asks may read.
    Explain(&'static str),
}

impl Refusal {
    const PLAIN: Refusal = Refusal::Code(0);
    const BUSY: Refusal = Refusal::Code(close_code::CAPS);

    pub(crate) fn decision(&self) -> Decision {
        match self {
            Refusal::Code(code) => Decision::Refuse { code: *code },
            Refusal::Explain(r) => Decision::Explain {
                reason: (*r).to_owned(),
            },
        }
    }
}

/// `memberOrRevoked`: a key that is, or was, a member is never a client.
pub fn member_or_revoked(v: &goat2_pen_proto::mesh::view::View, key: &str) -> bool {
    v.member_by_noise(key).is_some() || v.revoked.values().any(|m| m.noise_pub == key)
}

/// `webAccountClientID`: `web-acct:` and the first 8 bytes of SHA-256 of the browser's Noise key, in hex.
pub fn web_account_client_id(remote: &[u8; 32]) -> String {
    let sum = Sha256::digest(remote);
    let hex: String = sum[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("web-acct:{hex}")
}

fn ct(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

impl Clients {
    fn goat2_id(&self, name: &str) -> Option<String> {
        match self.regs.holder(name, "") {
            Holder::Goat2(r) if name == CLIENTS_SERVICE => Some(r.id),
            _ => None,
        }
    }

    /// The account reset generation now.
    pub(crate) fn epoch(&self) -> u64 {
        self.account_epoch.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Records the handshake (before anything is spent) and returns its ticket.
    fn track(
        self: &Arc<Self>,
        reg: String,
        key: &str,
        conn: &BoxConn,
        kind: Kind,
        slot: ClientSlot,
        roam: bool,
    ) -> ClientTicket {
        let pairing = matches!(kind, Kind::Pairing { .. });
        let account = matches!(kind, Kind::Account { .. } | Kind::TempWeb(_));
        // Read before the handshake is visible: a reset that starts after this either sees the handshake or ends
        // this epoch before the session registers.
        let epoch = self.epoch();
        let hs = self.live.track(&reg, key, pairing, account, conn.clone());
        ClientTicket {
            clients: Arc::clone(self),
            reg,
            hs,
            slot: Some(slot),
            kind,
            epoch,
            roam,
        }
    }

    /// The slot and handshake of a key admitted by a credential, after the credential checked out (the registration is
    /// read again: it may have ended meanwhile).
    fn credential_ticket(
        self: &Arc<Self>,
        name: &str,
        key: &str,
        conn: &BoxConn,
        kind: Kind,
        epoch: u64,
    ) -> Result<ClientTicket, Refusal> {
        let reg = self.goat2_id(name).ok_or(Refusal::PLAIN)?;
        if member_or_revoked(&self.core.view(), key) {
            return Err(Refusal::PLAIN);
        }
        let (relay, _) = path_of(conn);
        let (slot, roam) = self
            .slots
            .reserve_or_roam(Budget::Phones, &relay, key)
            .ok_or(Refusal::BUSY)?;
        let mut t = self.track(reg, key, conn, kind, slot, roam);
        // The credential was checked under `epoch`: a reset since then refuses it.
        t.epoch = epoch;
        // Tracked first, then checked again: an end after this point finds the handshake.
        if !self.regs.current(&t.reg) || self.epoch() != epoch {
            return Err(Refusal::PLAIN);
        }
        Ok(t)
    }

    /// The slot and handshake of a key registration `reg` lists; tracked first, then its listing is checked again.
    fn listed_ticket(
        self: &Arc<Self>,
        budget: Budget,
        reg: String,
        key: &str,
        conn: &BoxConn,
    ) -> Result<ClientTicket, Refusal> {
        let (relay, _) = path_of(conn);
        let (slot, roam) = self
            .slots
            .reserve_or_roam(budget, &relay, key)
            .ok_or(Refusal::BUSY)?;
        let t = self.track(reg, key, conn, Kind::Listed, slot, roam);
        if self.regs.listed(&t.reg, key).is_none() {
            return Err(Refusal::PLAIN);
        }
        Ok(t)
    }

    /// `admitClient`: the decision on a kind 0x01 service stream from a key that is not a member, before message 2.
    pub fn admit_client(
        self: &Arc<Self>,
        remote: &[u8; 32],
        p: &SessionPayload,
        conn: &BoxConn,
    ) -> Result<ClientTicket, Refusal> {
        let Ok(credential) = p.client_credential() else {
            return Err(Refusal::PLAIN);
        };
        let key = encode_b64url(remote);
        let name = p.name.as_deref().unwrap_or_default();
        if p.stream != "service"
            || !valid_service_name(name)
            || member_or_revoked(&self.core.view(), &key)
        {
            return Err(Refusal::PLAIN);
        }
        // One read of the registration: its listing of the key and its generations together, as Go's one lock.
        let reg = match self.regs.holder(name, &key) {
            Holder::Goat2(r) if name == CLIENTS_SERVICE => r,
            // A browser is admitted by its listing alone: any account or web credential beside it, and any key the
            // list does not name, gets the plain refusal.
            Holder::Browser { id, listed } if listed && credential.is_none() => {
                return self.listed_ticket(Budget::Browsers, id, &key, conn);
            }
            Holder::None if name == CLIENTS_SERVICE => {
                return Err(Refusal::Explain(REFUSED_UNREGISTERED));
            }
            _ => return Err(Refusal::PLAIN),
        };
        if reg.listed.is_some() {
            if matches!(credential, Some(ClientCredential::TempWebGrant(_))) {
                return Err(Refusal::PLAIN);
            }
            return self.listed_ticket(Budget::Phones, reg.id, &key, conn);
        }
        match credential {
            Some(ClientCredential::TempWebGrant(g)) => {
                let epoch = self.epoch();
                let sess = self.admit_temp_web(remote, g).ok_or(Refusal::PLAIN)?;
                self.credential_ticket(name, &key, conn, Kind::TempWeb(Box::new(sess)), epoch)
            }
            Some(ClientCredential::Assertion(a)) => {
                let epoch = self.epoch();
                let id = self
                    .verify_account_assertion(remote, a)
                    .ok_or(Refusal::PLAIN)?;
                self.credential_ticket(name, &key, conn, Kind::Account { client_id: id }, epoch)
            }
            None if reg.generation > 0 && reg.vouched == reg.generation => {
                Err(Refusal::Explain(REFUSED_UNLISTED))
            }
            None => Err(Refusal::PLAIN),
        }
    }

    /// `admitPairing`: a kind 0x03 service-pair handshake before message 2. The invite must be the live one of the
    /// goat2 registration with budget left and a phone slot free; the handshake is tracked, then one answer is spent
    /// and the invite's PSK returned with the instance it belongs to.
    pub fn admit_pairing(
        self: &Arc<Self>,
        remote: &[u8; 32],
        p: &SessionPayload,
        conn: &BoxConn,
    ) -> Result<(ClientTicket, Zeroizing<[u8; 32]>), Refusal> {
        let name = p.name.as_deref().unwrap_or_default();
        let invite = p.invite.as_deref().unwrap_or_default();
        if !valid_service_name(name) || !valid_invite_id(invite) {
            return Err(Refusal::PLAIN);
        }
        let reg = self.goat2_id(name).ok_or(Refusal::PLAIN)?;
        let now = || self.core.now_ms();
        if !self.regs.pairing_open(&reg, invite, &now) {
            return Err(Refusal::PLAIN);
        }
        let key = encode_b64url(remote);
        let (relay, _) = path_of(conn);
        let slot = self.slots.reserve(&relay, &key).ok_or(Refusal::BUSY)?;
        let kind = Kind::Pairing {
            invite: invite.to_owned(),
            instance: 0,
        };
        // Tracked before the spend: a registration that ends after the spend finds the handshake.
        let mut t = self.track(reg, &key, conn, kind, slot, false);
        let (psk, instance) = self
            .regs
            .spend_pairing(&t.reg, invite, &now)
            .ok_or(Refusal::PLAIN)?;
        t.kind = Kind::Pairing {
            invite: invite.to_owned(),
            instance,
        };
        Ok((t, psk))
    }

    /// `verifySameAccountClientAssertion`: a valid, unexpired assertion signed by this mesh's bound login key, for the
    /// bound account, binding `remote`, not revoked and not in the deny cooldown; the derived client id.
    pub fn verify_account_assertion(&self, remote: &[u8; 32], a: &Assertion) -> Option<String> {
        if self.account.deleting() {
            return None;
        }
        let v = self.core.view();
        let bound = self.account.bound(&v)?;
        a.check(&bound.binding, self.core.now_ms().div_euclid(1000))
            .ok()?;
        let key = encode_b64url(remote);
        if a.claims.noise_pub != key
            || member_or_revoked(&v, &key)
            || v.revoked.contains_key(&a.claims.sign_pub)
        {
            return None;
        }
        if self.account.denied(&a.claims.sign_pub, self.core.now_ms()) {
            return None;
        }
        Some(web_account_client_id(remote))
    }

    /// `allowLoopbackTempWebOrigin`.
    fn loopback_origins(&self) -> bool {
        self.allow_loopback || self.core.channel() == goat2_pen_proto::wire::ChannelTag::Dev
    }

    /// `admitTempWeb`: every check of a phone-signed grant (version, scope, audience, ids, origin, the browser's key in
    /// constant time, lifetimes, the bound mesh and account, the approving phone listed with a pinned key and not
    /// revoked, the signature), then the book's freshness, replay and reconnect rules.
    pub fn admit_temp_web(
        &self,
        remote: &[u8; 32],
        g: &TempWebGrantV1,
    ) -> Option<goat2_pen_proto::control::answers::TempWebSession> {
        if self.account.deleting()
            || g.v != 1
            || g.scope != TEMP_WEB_SCOPE
            || g.target_node_id != self.core.keys().node_id
        {
            return None;
        }
        if !valid_temp_web_id(&g.grant_id)
            || !valid_temp_web_id(&g.session_id)
            || !valid_temp_web_id(&g.nonce)
        {
            return None;
        }
        if !valid_id(&g.approver_phone_id)
            || !valid_temp_web_origin(&g.origin, self.loopback_origins())
        {
            return None;
        }
        let remote_key = encode_b64url(remote);
        if !ct(&g.web_noise_pub, &remote_key) || decode_key32(&g.web_sign_pub).is_none() {
            return None;
        }
        if g.expires_at_ms <= g.issued_at_ms {
            return None;
        }
        let ttl = g.expires_at_ms - g.issued_at_ms;
        if !(MIN_TTL_MS..=MAX_TTL_MS).contains(&ttl)
            || !(MIN_IDLE_MS..=MAX_IDLE_MS).contains(&g.idle_timeout_ms)
        {
            return None;
        }
        let now = u64::try_from(self.core.now_ms()).ok().filter(|n| *n > 0)?;
        if now >= g.expires_at_ms {
            return None;
        }
        let _account = self.account.lock();
        if self.account.deleting() {
            return None;
        }
        let v = self.core.view();
        let bound = self.account.bound(&v)?;
        if bound.mesh_id.is_empty()
            || g.mesh_id != bound.mesh_id
            || bound.account_id.is_empty()
            || g.account_id != bound.account_id
        {
            return None;
        }
        if member_or_revoked(&v, &remote_key) || v.revoked.contains_key(&g.web_sign_pub) {
            return None;
        }
        let phone = self.regs.client_by_id(&g.approver_phone_id)?;
        let pinned = decode_key32(&phone.sign_pub)?;
        if self
            .room
            .is_phone_revoked(&bound.account_id, &bound.mesh_id, &phone.noise_pub)
        {
            return None;
        }
        grant::verify(g, &pinned).ok()?;
        self.temp_web.admit(g, &remote_key, now)
    }

    /// Whether `l` is still admitted by what admitted it (the checks of `registerClient` and `commitClient` besides
    /// the registration being current).
    fn still_admitted(&self, l: &ClientLive) -> bool {
        let v = self.core.view();
        if !l.is_pairing() && member_or_revoked(&v, &l.remote) {
            return false;
        }
        match &l.kind {
            Kind::Listed => self.regs.listed(&l.reg, &l.remote).is_some(),
            Kind::Pairing { .. } => true,
            Kind::Account { .. } => {
                l.epoch == self.epoch()
                    && !self.account.deleting()
                    && self.account.bound(&v).is_some()
            }
            Kind::TempWeb(s) => {
                l.epoch == self.epoch()
                    && !self.account.deleting()
                    && self.account.bound(&v).is_some()
                    && self.temp_web.is_active(
                        &s.session_id,
                        &l.remote,
                        u64::try_from(self.core.now_ms()).unwrap_or(0),
                    )
            }
        }
    }

    /// `registerClient`: records a confirmed session while its registration is current and still admits it; a
    /// pairing burns its invite in the same step.
    pub(crate) fn register(&self, l: &Arc<ClientLive>, slot: Option<&ClientSlot>) -> bool {
        self.live.insert(l);
        let now = || self.core.now_ms();
        let ok = self.regs.current(&l.reg)
            && self.still_admitted(l)
            && match &l.kind {
                Kind::Pairing { instance, .. } => self.regs.burn_pairing(&l.reg, *instance, &now),
                _ => true,
            };
        if !ok {
            // The caller's cleanup (armed before this publication) closes it and signals any waiter that selected it.
            self.live.remove(l);
            return false;
        }
        if let Some(s) = slot {
            self.slots.own(s, Arc::clone(l));
        }
        true
    }

    /// `commitClient`: the identity line J for a delivery of `l`, once the program proved its key; it fails once `l`
    /// is closing, its registration ended or was replaced, or what admitted it no longer does.
    pub(crate) fn commit_client(&self, l: &ClientLive) -> Result<String, DeliveryError> {
        let replaced = |why: &str| DeliveryError {
            cause: cause::REPLACED,
            error: why.to_owned(),
        };
        if l.claimed().is_some() || l.session.cut().code().is_some() {
            return Err(replaced("the client session is closing"));
        }
        let v = self.core.view();
        if !l.is_pairing() && member_or_revoked(&v, &l.remote) {
            return Err(replaced("the client key is now a member's"));
        }
        if !self.regs.current(&l.reg) || !self.still_admitted(l) {
            return Err(replaced(
                "the client is no longer listed by a current registration",
            ));
        }
        let service = self
            .regs
            .service(&l.reg)
            .ok_or_else(|| replaced("the registration ended"))?;
        let (mesh, me, name) = (
            v.mesh_id.as_str(),
            self.core.keys().node_id.as_str(),
            service.as_str(),
        );
        let line = match &l.kind {
            Kind::Listed => {
                let id = self
                    .regs
                    .listed(&l.reg, &l.remote)
                    .map(|c| c.id)
                    .unwrap_or_default();
                client_identity_line(mesh, me, &id, &l.remote, name, false)
            }
            Kind::Account { client_id } => {
                client_identity_line(mesh, me, client_id, &l.remote, name, true)
            }
            Kind::Pairing { invite, .. } => {
                let sas = encode_b64url(&pair_sas(l.session.handshake_hash()));
                pairing_identity_line(mesh, me, invite, &l.remote, &sas, name)
            }
            Kind::TempWeb(s) => {
                let web = TempWebIdentity {
                    session_id: &s.session_id,
                    noise_pub: &l.remote,
                    origin: &s.origin,
                    expires_at_ms: s.expires_at_ms,
                    idle_timeout_ms: s.idle_timeout_ms,
                    approver_phone_id: &s.approver_phone_id,
                };
                temp_web_identity_line(mesh, me, &web, name)
            }
        };
        line.ok_or_else(|| DeliveryError {
            cause: cause::MALFORMED,
            error: "an identifier, key or name is outside its alphabet".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `webAccountClientID` is `web-acct:` and 16 lowercase hex characters, as the identity line requires.
    #[test]
    fn web_account_ids() {
        let id = web_account_client_id(&[1; 32]);
        assert_eq!(id.len(), "web-acct:".len() + 16);
        assert!(
            client_identity_line(
                &"a".repeat(26),
                &"b".repeat(26),
                &id,
                &encode_b64url(&[1; 32]),
                "goat2",
                true
            )
            .is_some()
        );
    }
}
