//! Live session state and per-frame / live-revocation enforcement for an authenticated phone or
//! temporary-web WebSocket stream.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_contracts::{ClientFrame, HostFrame, PhoneTrustLevel, RequestOutcome};
use goat2_host_mesh::temp_web_sessions::{TemporaryWebSessionGuard, TemporaryWebSessions};
use goat2_mesh::pen::ServiceClient;
use tokio::sync::watch;

use crate::phones::{PhoneConnectionGuard, Phones};

use super::auth::{PhoneDeliveryClient, delivery_session_grant, now_unix_ms, still_active};
use super::live_view::MobileLiveView;
use super::policy::{phone_frame_allowed_for_grant, temporary_web_frame_allowed};
use super::{roster, sockets};

/// The scope a pairing needs for host-wide phone alerts (they name threads, bots and requests).
pub(in crate::ws) const PHONE_ALERTS_SCOPE: &str = "orchestration:read";

/// What a sealed push of this host is addressed with: the relay account and the environment id the phone was told.
#[derive(Clone)]
pub(in crate::ws) struct SealTarget {
    pub(in crate::ws) account_id: String,
    pub(in crate::ws) environment_id: String,
}

/// Live state held by [crate::ws::connection] for an authenticated phone or temporary web stream.
pub(in crate::ws) struct PhoneSession {
    pub(super) client: Arc<PhoneDeliveryClient>,
    pub(super) phones: Arc<Phones>,
    pub(super) temp_web: Arc<TemporaryWebSessions>,
    pub(super) membership: watch::Receiver<u64>,
    pub(super) temp_web_rev: watch::Receiver<u64>,
    pub(super) gate: watch::Receiver<bool>,
    pub(super) mobile_live_view: MobileLiveView,
    pub(super) seal_target: Option<SealTarget>,
    /// This socket's part in the check that a newer socket of the phone starts (phone_sockets.rs).
    pub(super) challenge: Option<sockets::Challenge>,
    pub(super) _guard: Option<PhoneConnectionGuard>,
    pub(super) _temp_guard: Option<TemporaryWebSessionGuard>,
}

fn refuse_captcha_done(
    frame: &ClientFrame,
    client: Option<&PhoneDeliveryClient>,
    local_window: bool,
) -> Option<HostFrame> {
    let ClientFrame::ResolveRequest {
        req_id,
        request_id,
        outcome: RequestOutcome::Accept,
        ..
    } = frame
    else {
        return None;
    };
    let person = match client {
        None => local_window,
        Some(PhoneDeliveryClient::Client(c)) => !c.account_verified,
        Some(PhoneDeliveryClient::TemporaryWeb(_)) => false,
    };
    let card = request_id
        .as_str()
        .strip_prefix(crate::screen::handoff_lease::CARD_ID);
    if person || !card.is_some_and(|rest| rest.starts_with('_')) {
        return None;
    }
    let error = crate::api::command_error(
        crate::api::Reason::NotAllowed,
        "Choose Done in GOAT on this computer or on a phone paired with it.",
    );
    Some(HostFrame::command_err(req_id.clone(), error))
}

#[cfg(test)]
#[test]
fn only_this_window_and_a_paired_phone_finish_a_captcha_card() {
    let frame = |id: &str, outcome: &str| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "resolve_request", "reqId": "r", "clientRequestId": "c",
            "threadId": "t", "requestId": id, "outcome": outcome,
        }))
        .unwrap()
    };
    let client = |account_verified| {
        PhoneDeliveryClient::Client(ServiceClient {
            id: "p".into(),
            noise_pub: "k".into(),
            account_verified,
        })
    };
    let (paired, signed_in) = (client(false), client(true));
    let card = crate::util::new_id(crate::screen::handoff_lease::CARD_ID);
    for (client, window, may) in [
        (None, true, true),
        (None, false, false),
        (Some(&paired), false, true),
        (Some(&signed_in), false, false),
        (Some(&signed_in), true, false),
    ] {
        let refused =
            |id: &str, outcome| refuse_captcha_done(&frame(id, outcome), client, window).is_some();
        assert_eq!(refused(&card, "accept"), !may);
        assert!(!refused(&card, "cancel") && !refused("captchas_1", "accept"));
    }
}

impl PhoneSession {
    /// The answer to Done on a CAPTCHA card from a connection that is not certainly the person's: only the window of
    /// this computer and a phone paired with this host may say it. A browser that is only signed in to the account has
    /// a phone's rights too, and one that holds the token may be anywhere. Both can still dismiss the card.
    pub(in crate::ws) fn captcha_done_refusal(
        frame: &ClientFrame,
        phone: Option<&Self>,
        local_window: bool,
    ) -> Option<HostFrame> {
        refuse_captcha_done(frame, phone.map(|p| p.client.as_ref()), local_window)
    }

    /// For the connection, once.
    pub(in crate::ws) fn take_challenge(&mut self) -> Option<sockets::Challenge> {
        self.challenge.take()
    }

    /// Whether this remote session may hold a keep-awake activity lease. Ephemeral read-only
    /// temporary web guest sessions are excluded so they never pin the host awake.
    pub(in crate::ws) fn allows_keep_awake_lease(&self) -> bool {
        !self.client.is_temporary_web()
    }

    /// The listed phone behind this session and where its sealed pushes go; None for a verified browser, a temporary
    /// web session and a host without a push relay.
    pub(in crate::ws) fn seal_phone(&self) -> Option<(ServiceClient, SealTarget)> {
        match self.client.as_ref() {
            PhoneDeliveryClient::Client(c) if !c.account_verified => {
                Some((c.clone(), self.seal_target.clone()?))
            }
            _ => None,
        }
    }

    /// Whether this pairing may get a host-wide phone alert (thread, bot and request ids) now, checked by the alert
    /// forwarder for every alert: the session is still admitted and its pairing's current grant holds
    /// [PHONE_ALERTS_SCOPE]. A temporary web session never gets them, whatever its read scopes.
    pub(in crate::ws) fn alert_reader(&self) -> crate::ws::notification_dismiss::AlertReader {
        let (gate, phones, temp_web, client) = (
            self.gate.clone(),
            self.phones.clone(),
            self.temp_web.clone(),
            self.client.clone(),
        );
        std::sync::Arc::new(move || {
            !client.is_temporary_web()
                && still_active(&gate, &phones, &temp_web, &client)
                && delivery_session_grant(&phones, &client)
                    .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == PHONE_ALERTS_SCOPE))
        })
    }

    /// Live membership, gate, and host-authoritative scope check.
    pub(in crate::ws) fn frame_allowed(&self, frame: &ClientFrame) -> bool {
        if !self.is_still_active() {
            return false;
        }
        match self.client.as_ref() {
            PhoneDeliveryClient::TemporaryWeb(t) => {
                // Touch idle timer ONLY — never extends hard absolute expires_at_ms.
                self.temp_web.touch_activity(&t.session_id);
                temporary_web_frame_allowed(frame)
            }
            PhoneDeliveryClient::Client(c) => {
                let Some((trust_level, scopes)) =
                    delivery_session_grant(&self.phones, &self.client)
                else {
                    return false;
                };
                // Only admission to the dedicated Hub read. The generic settings path is
                // still closed and cannot supply the live grant or generation checks.
                if let ClientFrame::ListBots {
                    machine: Some(_), ..
                } = frame
                {
                    return !c.account_verified && roster::reader(trust_level, &scopes);
                }
                // Only admission to the dedicated Hub model change (phone_roster.rs), which binds it
                // to the live Pool owner; every other update_bot naming a machine stays closed.
                if let ClientFrame::UpdateBot {
                    machine: Some(_), ..
                } = frame
                {
                    return !c.account_verified
                        && roster::model_writer(trust_level, &scopes)
                        && roster::phone_model_change(frame);
                }
                if roster::is_hub_relay_frame(frame) {
                    return !c.account_verified
                        && roster::hub_relay_admitted(frame, trust_level, &scopes);
                }
                // A browser of the account is in no list, so nobody could take the Vault away from it again.
                if c.account_verified
                    && (frame.is_vault()
                        || matches!(
                            frame,
                            ClientFrame::MachineCheck { .. } | ClientFrame::SecretProviders { .. }
                        ))
                {
                    return false;
                }
                if !self.mobile_live_view.admits(frame) {
                    return false;
                }
                // A web session of the same account has the owner's scopes, but it is no device that the person
                // paired with this host, so it cannot take the Vault fence away from agents.
                if c.account_verified
                    && matches!(
                        frame,
                        ClientFrame::UpdateSettings {
                            vault_fence_enabled: Some(_),
                            ..
                        }
                    )
                {
                    return false;
                }
                phone_frame_allowed_for_grant(frame, trust_level, &scopes)
            }
        }
    }

    /// Lane W2-B12: whether this session may answer an approval card from chat
    /// (`send_chat_approval`): a listed, still-admitted pairing (never a temporary web session or
    /// an unlisted account-verified browser) whose live grant has owner trust and
    /// `orchestration:operate`.
    pub(in crate::ws) fn may_answer_chat_approval(&self) -> bool {
        if !self.is_still_active() {
            return false;
        }
        let PhoneDeliveryClient::Client(client) = self.client.as_ref() else {
            return false;
        };
        if client.account_verified {
            return false;
        }
        delivery_session_grant(&self.phones, &self.client).is_some_and(|(trust, scopes)| {
            trust == PhoneTrustLevel::Owner && scopes.iter().any(|s| s == "orchestration:operate")
        })
    }

    /// A live check that this session is still admitted and still holds `scope`, for a push task
    /// that outlives one frame (the appearance push checks it before every frame it sends).
    pub(in crate::ws) fn scope_check(
        &self,
        scope: &'static str,
    ) -> impl Fn() -> bool + Send + Sync + 'static {
        let gate = self.gate.clone();
        let phones = self.phones.clone();
        let temp_web = self.temp_web.clone();
        let client = self.client.clone();
        move || {
            still_active(&gate, &phones, &temp_web, &client)
                && delivery_session_grant(&phones, &client)
                    .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == scope))
        }
    }

    /// Synchronous membership and gate check so a frame racing with revocation, expiry, or Pen
    /// session end can never execute.
    pub(in crate::ws) fn is_still_active(&self) -> bool {
        still_active(&self.gate, &self.phones, &self.temp_web, &self.client)
    }

    /// This session as the sender of a secret frame. Only a paired phone has a device key.
    pub(in crate::ws) fn sealed_sender(&self) -> crate::api::SealedSender {
        match self.client.as_ref() {
            PhoneDeliveryClient::Client(c) if c.account_verified => {
                crate::api::SealedSender::AccountBrowser
            }
            PhoneDeliveryClient::Client(c) => crate::api::SealedSender::Phone {
                id: c.id.clone(),
                noise_pub: c.noise_pub.clone(),
            },
            PhoneDeliveryClient::TemporaryWeb(_) => crate::api::SealedSender::WebSession,
        }
    }

    /// This session as the sender of a plain secret answer. None for a browser: it is in no list, so nobody can remove it.
    pub(in crate::ws) fn plain_sender(
        &self,
    ) -> Option<goat2_host_mesh::secret_intake::plain::PlainSender> {
        match self.client.as_ref() {
            PhoneDeliveryClient::Client(c) if !c.account_verified => Some(
                goat2_host_mesh::secret_intake::plain::PlainSender::Phone(c.id.clone()),
            ),
            _ => None,
        }
    }

    /// The same check as [Self::is_still_active], readable by the command while it runs.
    pub(in crate::ws) fn authority(&self) -> goat2_host_mesh::caller_authority::CallerAuthority {
        let gate = self.gate.clone();
        let phones = self.phones.clone();
        let temp_web = self.temp_web.clone();
        let client = self.client.clone();
        goat2_host_mesh::caller_authority::CallerAuthority::new(move || {
            still_active(&gate, &phones, &temp_web, &client)
        })
    }

    /// Returns the host's [`TemporaryWebSessions`] alert hub ONLY if this connection belongs to a
    /// listed `PhoneTrustLevel::Owner` phone (never `TemporaryWeb` or unlisted web sessions).
    pub(in crate::ws) fn owner_temp_web_sessions(&self) -> Option<Arc<TemporaryWebSessions>> {
        let PhoneDeliveryClient::Client(c) = self.client.as_ref() else {
            return None;
        };
        if c.account_verified {
            return None;
        }
        let (trust, _) = self.phones.session_grant(&c.id, &c.noise_pub)?;
        (trust == PhoneTrustLevel::Owner).then(|| self.temp_web.clone())
    }

    /// Clears "alive" once this phone is removed, also while its connection is busy writing.
    pub(in crate::ws) fn clear_when_removed(
        &self,
        alive: Arc<AtomicBool>,
    ) -> tokio::task::JoinHandle<()> {
        let (paired, mut membership) = (self.authority(), self.membership.clone());
        tokio::spawn(async move {
            while paired.is_allowed() && membership.changed().await.is_ok() {}
            alive.store(false, Ordering::SeqCst);
        })
    }

    /// Resolves immediately when the Pen service session ends, this phone/session is revoked,
    /// or a temporary web session reaches its hard absolute or idle TTL deadline.
    pub(in crate::ws) async fn wait_closed(&mut self) {
        loop {
            if !self.is_still_active() {
                tracing::info!(
                    client = %self.client.log_id(),
                    "pen client session closed: gate, revocation, or TTL"
                );
                return;
            }
            let deadline_sleep = match self.client.as_ref() {
                PhoneDeliveryClient::TemporaryWeb(t) => {
                    let now_ms = now_unix_ms();
                    let target_ms = self
                        .temp_web
                        .effective_deadline_ms(&t.session_id)
                        .unwrap_or(now_ms);
                    let rem_ms = target_ms.saturating_sub(now_ms).max(0) as u64;
                    Some(tokio::time::Instant::now() + Duration::from_millis(rem_ms))
                }
                PhoneDeliveryClient::Client(_) => None,
            };
            tokio::select! {
                res = self.gate.changed() => {
                    if res.is_err() || *self.gate.borrow() {
                        tracing::info!(client = %self.client.log_id(), "pen service session ended: closing stream");
                        return;
                    }
                }
                res = self.membership.changed() => {
                    if res.is_err() || !still_active(&self.gate, &self.phones, &self.temp_web, &self.client) {
                        tracing::info!(client = %self.client.log_id(), "phone revoked: closing stream");
                        return;
                    }
                }
                res = self.temp_web_rev.changed() => {
                    if res.is_err() || !still_active(&self.gate, &self.phones, &self.temp_web, &self.client) {
                        tracing::info!(client = %self.client.log_id(), "temporary web session revoked: closing stream");
                        return;
                    }
                }
                () = async {
                    if let Some(at) = deadline_sleep {
                        tokio::time::sleep_until(at).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    if !self.is_still_active() {
                        tracing::info!(client = %self.client.log_id(), "temporary web session TTL elapsed: closing stream");
                        return;
                    }
                }
            }
        }
    }
}
