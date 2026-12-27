//! The person's proactive settings and the bot's recent history, sent beside a Hub copy
//! ([crate::bot::proactive::hub_copy] says what they hold).

use super::replication::{copy_call_on, spool};
use super::*;
use crate::bot::proactive::hub_copy;

/// The spool keeps only the latest one.
const SLOT: &str = "proactive";

/// Sent before the copy's blocks, so no replica holds a whole copy without the person's last word
/// on it. A machine that cannot receive it is not asked.
pub(super) async fn send(
    host: &Host,
    v: &View,
    session: &mut wire::Session,
    operation: &str,
    features: super::super::FleetHubFeatures,
) -> Outcome<()> {
    if !features.proactive {
        return Ok(());
    }
    let from = host.clone();
    let state = tokio::task::spawn_blocking(move || {
        hub_copy::capture(&from, |copy| archive::clean(&from, copy))
    })
    .await
    .map_err(|_| "proactive Hub copy interrupted")??;
    let request = Request::Proactive {
        operation: operation.into(),
        state,
    };
    expect_ok(copy_call_on(host, v, session, request).await?)
}

pub(super) async fn receive(host: &Host, key: &str, request: Request) -> Outcome<Reply> {
    let Request::Proactive { operation, state } = request else {
        return Err("unsupported Hub transfer request".into());
    };
    require(key == operation, "wrong Hub stream")?;
    hub_copy::check(state.as_bytes())?;
    spool(host, move |db| {
        db.replace(SLOT, SLOT, b"1", state.as_bytes())
    })
    .await?;
    Ok(Reply::Ok {})
}

/// Before the bot can act here. A machine that was never sent one keeps its own settings.
pub(super) async fn install(host: &Host) -> Outcome<()> {
    let sent = spool(host, move |db| {
        db.meta(SLOT, SLOT)?
            .map(|_| db.load(SLOT, SLOT).map(|(_, state)| state))
            .transpose()
    })
    .await?;
    let Some(state) = sent else { return Ok(()) };
    let host = host.clone();
    tokio::task::spawn_blocking(move || hub_copy::install(&host, &state))
        .await
        .map_err(|_| "proactive settings interrupted")?
}
