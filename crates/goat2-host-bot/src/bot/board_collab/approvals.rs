//! A message between bots that needs the person's approval. Its checks run before the person is asked, its card says that it
//! waits for them, and once they approve it takes its place in the exchange like any other request.

use goat2_contracts::{BotExchangeReasonKnown, BotMessagePurposeKnown, RunId, ThreadId};
use goat2_host_core::bot::runtime::BoardWakeTicket;

use super::*;
use crate::api::SurfaceResult;

/// The key of the input an approved message becomes.
fn delivery(digest: &str) -> String {
    format!("approved-escalation:{digest}")
}

/// Checks the message `digest` stands for before the person is asked about it. Err: they are not asked.
pub fn before_approval(
    host: &Host,
    from: (&ThreadId, &RunId),
    to_thread: &ThreadId,
    digest: &str,
    about: &About,
) -> Result<Option<Prepared>, Refusal> {
    prepare_about(
        host,
        from.0,
        from.1,
        to_thread,
        &delivery(digest),
        false,
        about,
    )
}

impl Prepared {
    /// The person is asked now. Until they answer, nothing was sent.
    pub fn waits_for_person(mut self) {
        self.sent = true;
        reply_sink::unmark_request(&self.host, &self.to_thread, &self.delivery);
        let now_ms = chrono::Utc::now().timestamp_millis();
        with_flows(&self.host, |f| {
            let why = BotExchangeReasonKnown::ApprovalNeeded;
            (
                f.ledger.not_taken(&self.flow, &self.delivery, why, now_ms),
                (),
            )
        });
    }
}

/// The person approved the message: it is checked once more and takes its place.
#[allow(clippy::result_large_err)] // reason: the caller API returns the shared surface envelope
pub(crate) fn approved_hand_off(
    host: &Host,
    from: (&ThreadId, &RunId),
    to_thread: &ThreadId,
    digest: &str,
    text: &str,
    purpose: Option<BotMessagePurposeKnown>,
    subject: Option<&str>,
) -> Result<Option<Box<dyn BoardWakeTicket>>, SurfaceResult> {
    let about = cards::about(text, purpose, subject);
    let prepared =
        before_approval(host, from, to_thread, digest, &about).map_err(|r| surface(&r))?;
    Ok(prepared.map(|p| Box::new(remote::Arrived(p)) as Box<dyn BoardWakeTicket>))
}

/// The person said no, or the approval expired.
pub(crate) fn approval_refused(host: &Host, digest: &str) {
    let delivery = delivery(digest);
    with_flows(host, |f| {
        let asked = (f.ledger.flows.iter_mut().flat_map(|f| f.refused.iter_mut()))
            .find(|r| r.delivery == delivery);
        let changed = asked.map(|r| r.reason = BotExchangeReasonKnown::Permission);
        (changed.is_some(), ())
    });
}
