//! One admitted event on its way through the push relay.
//!
//! Phones that hold a key get a sealed push (pen-push/3): the relay sees devices, counters and ciphertext. The relay's
//! answer names the account's other devices, and only those get the older content-free push with its routing ids
//! (pen-push/2). When sealing is not possible the host sends the kind alone, without ids (pen-push/1), never pen-push/2.

use super::{
    credentials::PushCredentials,
    doorbell::{DoorbellEvent, OutputGate, Timeouts},
    preview::redact_alert_preview,
    seal_store::{SealStore, SealedBatch},
    sign::{
        NotifyOptions, NotifyRouting, PushKind, PushSigner, build_notify_with_routing,
        build_sealed_notify, node_id, random_event_id,
    },
};
use goat2_contracts::sealed_push::{
    MAX_SEALED_PUSH_BODY_BYTES, MAX_SEALED_PUSH_TITLE_BYTES, SEALED_PUSH_TTL_SEC,
    SEALED_PUSH_VERSION, SealedPushOp, SealedPushPayload, bot_structural_key,
    request_structural_key, thread_structural_key, valid_push_device_id,
};
use goat2_host_kit::push::config::PushRelayConfig;
use serde::Serialize;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ATTEMPTS: u32 = 3;
/// Longest request id carried in a sealed payload; a longer one still names its alert through the structural key.
const MAX_REQUEST_ID_BYTES: usize = 256;

/// How a send ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Sent {
    /// The relay took it (a dismiss: for every device).
    pub(super) ok: bool,
    /// Every registered device took it and there was at least one.
    pub(super) everywhere: bool,
}

/// What sending one event needs.
pub(super) struct Sender<'a> {
    pub(super) client: &'a reqwest::Client,
    pub(super) cfg: &'a PushRelayConfig,
    pub(super) credentials: &'a PushCredentials,
    pub(super) gate: &'a dyn OutputGate,
    pub(super) timeouts: Timeouts,
    pub(super) seal: Option<&'a Arc<SealStore>>,
}

/// The relay's answer to a notify: devices it reached, devices it could not reach now, and for a sealed notify the
/// devices without an envelope and the ones it does not know.
#[derive(Debug, Default)]
struct Counts {
    reached: u64,
    missed: u64,
    unsealed: Vec<String>,
    gone: Vec<String>,
}

enum Reply {
    Accepted(Option<Counts>),
    /// The relay does not take this request, now or later.
    Refused(u16),
    Failed,
}

/// Whom a push with today's generic copy goes to, and whether it names the thread.
struct Plain {
    targets: Option<Vec<String>>,
    with_ids: bool,
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

pub(super) fn retry_after(headers: &reqwest::header::HeaderMap) -> Duration {
    Duration::from_secs(
        headers
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(1)
            .min(5),
    )
}

/// The whole result a relay that serves dismiss answers. Every counter must be there; anything else is not proof the
/// push reached every device.
async fn counts(response: reqwest::Response) -> Option<Counts> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Result {
        accepted: u64,
        coalesced: u64,
        duplicate: u64,
        rate_limited: u64,
        unavailable: u64,
        #[serde(default)]
        unsealed_device_ids: Vec<String>,
        #[serde(default)]
        gone_device_ids: Vec<String>,
    }
    let body = response.bytes().await.ok()?;
    let r = serde_json::from_slice::<Result>(&body).ok()?;
    Some(Counts {
        reached: r.accepted + r.coalesced + r.duplicate,
        missed: r.rate_limited + r.unavailable,
        unsealed: r.unsealed_device_ids,
        gone: r.gone_device_ids,
    })
}

/// Preview text for a lock screen: no secrets, no control characters, at most max bytes.
fn preview_text(raw: &str, max: usize) -> Option<String> {
    let clean = goat2_secret_redaction::redact_text(raw);
    let line = clean
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.len() <= max {
        return (!line.is_empty()).then_some(line);
    }
    let mut end = max - '…'.len_utf8();
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    Some(format!("{}…", line[..end].trim_end()))
}

impl Sender<'_> {
    fn sealing(&self) -> Option<&Arc<SealStore>> {
        self.seal
            .filter(|store| self.cfg.seal_v1_enabled && store.active(&self.credentials.account_id))
    }

    /// Whether this account's pushes start with a sealed notify (the host then merges bot replies itself).
    pub(super) fn seals(&self) -> bool {
        self.sealing()
            .is_some_and(|store| !store.relay_is_older(&self.cfg.base_url))
    }

    pub(super) async fn send(&self, ev: &DoorbellEvent) -> Sent {
        let event_id = ev.event_id.clone().unwrap_or_else(random_event_id);
        match self.sealing() {
            Some(store) if self.seals() => self.sealed(store, ev, &event_id).await,
            // Only phones with a key can be told that one of several asks was answered.
            _ if ev.is_request_clear() => Sent::default(),
            _ => self.to_all(ev, &event_id).await,
        }
    }

    async fn to_all(&self, ev: &DoorbellEvent, event_id: &str) -> Sent {
        let plain = Plain {
            targets: None,
            with_ids: true,
        };
        self.plain(ev, event_id, plain).await
    }

    /// Whether the event may still go out: its thread's gate may have closed since it was admitted.
    async fn allowed(&self, ev: &DoorbellEvent) -> bool {
        ev.kind == PushKind::Dismiss || self.gate.allowed(&ev.thread_id).await
    }

    async fn post(&self, body: &impl Serialize) -> (Reply, Option<Duration>) {
        let result = self
            .client
            .post(format!("{}/v1/push/notify", self.cfg.base_url))
            .bearer_auth(&self.credentials.token)
            .json(body)
            .send()
            .await;
        match result {
            Ok(r) if r.status().is_success() => (Reply::Accepted(counts(r).await), None),
            Ok(r) if r.status().as_u16() == 429 => (Reply::Failed, Some(retry_after(r.headers()))),
            Ok(r) if r.status().is_server_error() => (Reply::Failed, None),
            Ok(r) => (Reply::Refused(r.status().as_u16()), None),
            Err(_) => (Reply::Failed, None),
        }
    }

    fn backoff(&self, attempt: u32) -> Duration {
        self.timeouts.backoff_base * (1 << (attempt - 1))
    }

    /// The generic push: the relay's fixed copy for the kind, with the thread's opaque ids or without any.
    async fn plain(&self, ev: &DoorbellEvent, event_id: &str, to: Plain) -> Sent {
        if ev.kind == PushKind::Dismiss && !to.with_ids {
            return Sent::default(); // A dismiss without its thread says nothing.
        }
        let mut event_id = event_id.to_owned();
        let routing = if to.with_ids {
            NotifyRouting {
                thread_id: Some(ev.thread_id.as_str().to_owned()),
                bot_id: ev.bot_id.clone(),
                environment_id: Some(node_id(&self.credentials.signer.public_key())),
            }
        } else {
            NotifyRouting::default()
        };
        let badge = to.with_ids.then(|| self.gate.badge_hint(ev.kind)).flatten();
        for attempt in 1..=ATTEMPTS {
            if !self.allowed(ev).await {
                break;
            }
            // A dismiss retry gets a new event id: the relay may have marked a device seen without queueing it.
            if attempt > 1 && ev.kind == PushKind::Dismiss {
                event_id = random_event_id();
            }
            let body = build_notify_with_routing(
                &self.credentials.signer,
                &self.credentials.account_id,
                ev.kind,
                &event_id,
                NotifyOptions {
                    ttl_sec: None,
                    badge_hint: badge,
                    ts_ms: now_ms(),
                },
                &routing,
                to.targets.clone(),
            );
            let delay = match self.post(&body).await {
                (Reply::Accepted(counts), _) => {
                    // A dismiss needs no device missed; an alert also needs a device that got it.
                    let none_missed = counts.as_ref().is_some_and(|c| c.missed == 0);
                    if ev.kind != PushKind::Dismiss || none_missed {
                        return Sent {
                            ok: true,
                            everywhere: none_missed && counts.is_some_and(|c| c.reached > 0),
                        };
                    }
                    self.backoff(attempt)
                }
                (Reply::Refused(_), _) => break,
                (Reply::Failed, delay) => delay.unwrap_or_else(|| self.backoff(attempt)),
            };
            if attempt < ATTEMPTS {
                tokio::time::sleep(delay).await;
            }
        }
        Sent::default()
    }

    /// Every attempt seals again: a sequence number belongs to one ciphertext, whatever changed since the last one.
    async fn batch(
        &self,
        store: &Arc<SealStore>,
        ev: &DoorbellEvent,
        event_id: &str,
        badge: Option<u32>,
    ) -> Option<SealedBatch> {
        let payload = self.payload(ev, event_id, badge);
        let (store, account) = (store.clone(), self.credentials.account_id.clone());
        let sealed = tokio::task::spawn_blocking(move || {
            store.seal(&account, |environment| payload.for_environment(environment))
        })
        .await;
        match sealed {
            Ok(Ok(batch)) => Some(batch),
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "push not sealed; sending a generic alert without ids");
                None
            }
            Err(_) => None,
        }
    }

    async fn sealed(&self, store: &Arc<SealStore>, ev: &DoorbellEvent, event_id: &str) -> Sent {
        let mut event_id = event_id.to_owned();
        let clear = ev.kind == PushKind::Dismiss;
        let badge = self.gate.badge_hint(ev.kind);
        for attempt in 1..=ATTEMPTS {
            if !self.allowed(ev).await {
                break;
            }
            if attempt > 1 && clear {
                event_id = random_event_id();
            }
            let Some(batch) = self.batch(store, ev, &event_id, badge).await else {
                return self.without_ids(ev, &event_id, None).await;
            };
            let (keyless, history_lost) = (batch.keyless.clone(), batch.history_lost);
            // Never rung with ids, whatever the relay's answer says about them.
            let mut private = batch.withheld.clone();
            private.extend(batch.envelopes.iter().map(|e| e.device_id.clone()));
            let body = build_sealed_notify(
                &self.credentials.signer,
                &self.credentials.account_id,
                &event_id,
                NotifyOptions {
                    ttl_sec: Some(SEALED_PUSH_TTL_SEC),
                    badge_hint: badge.filter(|_| clear),
                    ts_ms: now_ms(),
                },
                batch.withheld,
                batch.envelopes,
            );
            let delay = match self.post(&body).await {
                (Reply::Accepted(Some(counts)), _) => {
                    self.learn(store, &counts).await;
                    if clear && counts.missed > 0 && attempt < ATTEMPTS {
                        self.backoff(attempt)
                    } else {
                        return self
                            .others(ev, &event_id, counts, &private, keyless, history_lost)
                            .await;
                    }
                }
                // A 2xx that is not this relay's result proves nothing about any device.
                (Reply::Accepted(None), _) => self.backoff(attempt),
                (Reply::Refused(400 | 404 | 405 | 413), _) => {
                    return self.refused(store, ev, &event_id).await;
                }
                (Reply::Refused(_), _) => break,
                (Reply::Failed, delay) => delay.unwrap_or_else(|| self.backoff(attempt)),
            };
            if attempt < ATTEMPTS {
                tokio::time::sleep(delay).await;
            }
        }
        Sent::default()
    }

    /// Keeps what the relay's answer says: that it takes sealed pushes, and which registrations are gone.
    async fn learn(&self, store: &Arc<SealStore>, counts: &Counts) {
        let known = store.relay_seals(&self.cfg.base_url);
        if known && counts.gone.is_empty() {
            return;
        }
        let (store, base, account, gone) = (
            store.clone(),
            self.cfg.base_url.clone(),
            self.credentials.account_id.clone(),
            counts.gone.clone(),
        );
        let _ = tokio::task::spawn_blocking(move || {
            store.note_relay_seals(&base);
            if !gone.is_empty() {
                store.note_gone(&account, &gone);
            }
        })
        .await;
    }

    /// The account's phones that got no envelope: the ones without a key get today's push, the ones waiting for a new
    /// key only the kind.
    async fn others(
        &self,
        ev: &DoorbellEvent,
        event_id: &str,
        counts: Counts,
        private: &[String],
        keyless: Vec<String>,
        history_lost: bool,
    ) -> Sent {
        let mut parts = Vec::new();
        if counts.reached + counts.missed > 0 {
            parts.push(Sent {
                ok: ev.kind != PushKind::Dismiss || counts.missed == 0,
                everywhere: counts.missed == 0,
            });
        }
        if !ev.is_request_clear() {
            let mut unsealed = counts.unsealed;
            unsealed.retain(|id| valid_push_device_id(id) && !private.contains(id));
            unsealed.truncate(goat2_contracts::sealed_push::MAX_SEALED_PUSH_ENVELOPES);
            if history_lost {
                // Any of them may have held a key.
                if !unsealed.is_empty() && ev.kind != PushKind::Dismiss {
                    parts.push(self.without_ids(ev, event_id, Some(unsealed)).await);
                }
            } else if !unsealed.is_empty() {
                let to = Plain {
                    targets: Some(unsealed),
                    with_ids: true,
                };
                parts.push(self.plain(ev, event_id, to).await);
            }
            if !keyless.is_empty() && ev.kind != PushKind::Dismiss {
                parts.push(self.without_ids(ev, event_id, Some(keyless)).await);
            }
        }
        if parts.is_empty() {
            // Nobody to ring; the relay answered, so a dismiss is done.
            return Sent {
                ok: true,
                everywhere: false,
            };
        }
        let every = |f: fn(&Sent) -> bool| parts.iter().all(f);
        Sent {
            // An alert that reached any phone needs its dismiss later; a dismiss must reach all of them.
            ok: if ev.kind == PushKind::Dismiss {
                every(|s| s.ok)
            } else {
                parts.iter().any(|s| s.ok)
            },
            everywhere: every(|s| s.everywhere),
        }
    }

    /// The relay refused the sealed notify. One that never took one is older, and gets what it always got; one that
    /// did gets no ids now.
    async fn refused(&self, store: &Arc<SealStore>, ev: &DoorbellEvent, event_id: &str) -> Sent {
        if store.relay_seals(&self.cfg.base_url) || store.history_lost() {
            tracing::warn!(
                "the push relay does not take sealed pushes; sending alerts without ids"
            );
            return self.without_ids(ev, event_id, None).await;
        }
        store.note_relay_refused(&self.cfg.base_url);
        if ev.is_request_clear() {
            return Sent::default();
        }
        self.to_all(ev, event_id).await
    }

    async fn without_ids(
        &self,
        ev: &DoorbellEvent,
        event_id: &str,
        targets: Option<Vec<String>>,
    ) -> Sent {
        let to = Plain {
            targets,
            with_ids: false,
        };
        self.plain(ev, event_id, to).await
    }

    fn payload(&self, ev: &DoorbellEvent, event_id: &str, badge: Option<u32>) -> Payload {
        let alert = ev.kind != PushKind::Dismiss;
        // Read now, not when the alert was admitted: turning previews off applies to a retry too.
        let hide = self.gate.notification_settings().hide_previews;
        let title = (alert && !hide)
            .then(|| self.gate.thread_title(&ev.thread_id))
            .flatten();
        let body = alert
            .then(|| redact_alert_preview(ev.preview.as_deref(), hide))
            .flatten();
        Payload {
            kind: ev.kind,
            event_id: event_id.to_owned(),
            thread_id: ev.thread_id.as_str().to_owned(),
            bot_id: ev.bot_id.clone(),
            request_id: ev.request_id.clone(),
            title: title.and_then(|t| preview_text(&t, MAX_SEALED_PUSH_TITLE_BYTES)),
            body: body.and_then(|b| preview_text(&b, MAX_SEALED_PUSH_BODY_BYTES)),
            badge,
            ts_ms: now_ms(),
        }
    }
}

/// An event ready to seal, before the phone's name for this host is known.
struct Payload {
    kind: PushKind,
    event_id: String,
    thread_id: String,
    bot_id: Option<String>,
    request_id: Option<String>,
    title: Option<String>,
    body: Option<String>,
    badge: Option<u32>,
    ts_ms: i64,
}

impl Payload {
    fn for_environment(&self, environment: &str) -> SealedPushPayload {
        let structural_key = match (self.kind, &self.request_id, &self.bot_id) {
            (PushKind::NeedsYou | PushKind::Dismiss, Some(request), _) => {
                request_structural_key(environment, &self.thread_id, request)
            }
            (PushKind::BotReply, _, Some(bot)) => {
                bot_structural_key(environment, bot, &self.thread_id)
            }
            _ => thread_structural_key(environment, &self.thread_id),
        };
        SealedPushPayload {
            v: SEALED_PUSH_VERSION,
            op: if self.kind == PushKind::Dismiss {
                SealedPushOp::Clear
            } else {
                SealedPushOp::Alert
            },
            event_id: self.event_id.clone(),
            kind: self.kind.as_str().to_owned(),
            structural_key,
            environment_id: environment.to_owned(),
            thread_id: self.thread_id.clone(),
            bot_id: self.bot_id.clone(),
            request_id: self
                .request_id
                .clone()
                .filter(|id| id.len() <= MAX_REQUEST_ID_BYTES),
            title: self.title.clone(),
            subtitle: None,
            body: self.body.clone(),
            badge_count: self.badge,
            ts_ms: self.ts_ms,
            ttl_sec: SEALED_PUSH_TTL_SEC,
        }
    }
}
