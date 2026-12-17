//! Local admission is independent of control-plane availability. A retired
//! machine must honor its durable freeze even when restarted with Pool off.
use goat2_host_core::bot::runtime::BotWrite;

use super::transfer;
use crate::core::Host;

pub(crate) async fn begin(host: &Host) -> Result<BotWrite, String> {
    let mut write = BotWrite::admit(host)?;
    if super::pool::automatic(host) {
        if !super::pool::switch(host) {
            return Err("Hub bot writes require the Pool to be enabled".into());
        }
        write.protect(transfer::begin(host).await?);
        if host.bot_runtime().bot_writes_frozen(host) {
            return Err("Hub froze during write admission".into());
        }
    }
    Ok(write)
}

pub(crate) async fn claim_timers(
    host: &Host,
    claim: &mut (dyn FnMut() + Send),
    release: &mut (dyn FnMut(&str) + Send),
) -> Result<(), String> {
    let _ticket = BotWrite::admit(host)?;
    if !super::pool::automatic(host) {
        claim();
        return Ok(());
    }
    if !super::pool::switch(host) {
        return Err("Hub bot writes require the Pool to be enabled".into());
    }
    transfer::claim_timers(host, claim, release).await
}

pub(crate) async fn flush(host: &Host) -> Result<(), String> {
    transfer::flush(host).await?;
    // Board journals are durable at commit and are what a move captures; their derived snapshots
    // are written too, so the source's boards reopen from a snapshot matching the captured copy.
    let boards = host.board().clone();
    tokio::task::spawn_blocking(move || boards.flush())
        .await
        .map_err(|_| "board flush interrupted")?
        .map_err(|error| format!("cannot flush boards: {error}"))
}

/// Busy is retryable and leaves admission closed. The coordinator owns the
/// transition lock, durable adoption or abort, and brain permit revocation.
pub(crate) async fn freeze(host: &Host) -> Result<(), String> {
    host.bot_admission().freeze(&host.options().data_dir)
}

pub(crate) fn thaw(host: &Host) {
    if !host.bot_runtime().bot_writes_frozen(host) {
        return;
    }
    if let Err(error) = host.bot_admission().thaw(&host.options().data_dir) {
        tracing::error!(%error, "Hub bot writes remain frozen");
        return;
    }
    // Frozen queue permits were discarded. Re-enter through the mailbox and
    // its fresh ownership check. A Stop-held queue stays held.
    for card in host.store().cards() {
        if card.kind == goat2_contracts::ThreadKind::Bot
            && card.status == goat2_contracts::ThreadStatus::Queued
            && !host.is_queue_held(&card.id)
        {
            host.send(&card.id, crate::core::actor::Msg::Tick);
        }
    }
}
