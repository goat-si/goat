//! What a main bot takes along when it moves to another machine besides its archive: the person's
//! proactive settings, so a stop holds there too, and what the bot said and read lately, so it can
//! follow up. The archive's own format is unchanged; an older machine is not sent this and keeps
//! its own settings.
//!
//! Settings only ever make the new machine quieter ([silence::quieter_of]). Rows are typed and
//! pass the archive's redaction. Approval nonces, thread cursors and links to threads of the old
//! machine stay behind, and the claims in the archive stay the authority on what was shown.

use goat2_contracts::{ProactiveBotSettings, ProactiveBriefing, ProactiveDraft};
use goat2_host_core::core::Host;
use serde::{Deserialize, Serialize};

use super::silence;
use super::store::{Delivery, ProactiveStore, Recommendation, SourceWatermark};
use crate::bot::HostBots;

/// Text inside one Hub request: escaping can double it, and it must stay below
/// goat2_host_peer::rpc::FLEET_HUB_MAX_BYTES.
pub(crate) const MAX_BYTES: usize = 512 * 1024;
const MAX_BRIEFINGS: u32 = 20;
const MAX_WATERMARKS: usize = 400;
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HubCopy {
    version: u32,
    settings: ProactiveBotSettings,
    #[serde(default)]
    watermarks: Vec<SourceWatermark>,
    #[serde(default)]
    briefings: Vec<CopiedBriefing>,
    #[serde(default)]
    drafts: Vec<ProactiveDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CopiedBriefing {
    briefing: ProactiveBriefing,
    said: Option<String>,
    #[serde(default)]
    recommendations: Vec<Recommendation>,
}

fn rows(copy: &mut HubCopy, store: &ProactiveStore) -> Result<(), String> {
    let said = store.delivered_since(0)?;
    copy.watermarks = store.portable_watermarks(MAX_WATERMARKS)?;
    copy.briefings = store
        .list_briefings(MAX_BRIEFINGS)?
        .into_iter()
        .map(|mut briefing| {
            for item in &mut briefing.items {
                item.thread_id = None;
            }
            let delivered = said.iter().find(|d| d.briefing_id == briefing.id);
            CopiedBriefing {
                said: delivered.map(|d| d.text.clone()),
                recommendations: delivered
                    .map(|d| d.recommendations.clone())
                    .unwrap_or_default(),
                briefing,
            }
        })
        .collect();
    copy.drafts = store
        .list_drafts(50)?
        .into_iter()
        .filter(|d| d.status == goat2_contracts::ProactiveDraftStatus::Pending)
        .collect();
    Ok(())
}

/// The copy as sent. The settings always travel; rows that cannot be read, cleaned or fitted are
/// left out.
pub(crate) fn capture(
    host: &Host,
    clean: impl Fn(&HubCopy) -> Result<HubCopy, String>,
) -> Result<String, String> {
    let settings_only = HubCopy {
        version: VERSION,
        settings: {
            // The rules stay on the machine where the person made them, like the channel list.
            let mut settings = host.settings_store().get().proactive_bot;
            settings.sources.watches.clear();
            settings
        },
        watermarks: Vec::new(),
        briefings: Vec::new(),
        drafts: Vec::new(),
    };
    let encode = |copy: &HubCopy| serde_json::to_string(copy).map_err(|e| e.to_string());
    if let Some(store) = host.bot_services().proactive.opened() {
        let mut full = settings_only.clone();
        let bytes = rows(&mut full, &store)
            .and_then(|()| clean(&full))
            .and_then(|cleaned| encode(&cleaned));
        match bytes {
            Ok(bytes) if bytes.len() <= MAX_BYTES => return Ok(bytes),
            Ok(_) => tracing::debug!("proactive history is too large for the Hub copy"),
            Err(error) => tracing::debug!(%error, "proactive history left out of the Hub copy"),
        }
    }
    encode(&settings_only)
}

pub(crate) fn check(bytes: &[u8]) -> Result<HubCopy, String> {
    if bytes.len() > MAX_BYTES {
        return Err("proactive Hub copy exceeds budget".into());
    }
    let copy: HubCopy =
        serde_json::from_slice(bytes).map_err(|_| "malformed proactive Hub copy")?;
    if copy.version != VERSION
        || copy.briefings.len() > MAX_BRIEFINGS as usize
        || copy.watermarks.len() > MAX_WATERMARKS
    {
        return Err("unsupported proactive Hub copy".into());
    }
    Ok(copy)
}

/// The bot now runs here. The settings come first and must be saved; without them the move is not
/// finished. History is a help, so a row that cannot be saved is only logged.
pub(crate) fn install(host: &Host, bytes: &[u8]) -> Result<(), String> {
    let copy = check(bytes)?;
    if host.settings_store().is_authoritative() {
        host.settings_store().update(|s| {
            s.proactive_bot = silence::quieter_of(&s.proactive_bot, &copy.settings);
        })?;
    }
    // Off here: no database is created for history nobody will read.
    if !host.settings_store().get().proactive_bot.enabled {
        return Ok(());
    }
    let state = &host.bot_services().proactive;
    let saved = state.store(host).and_then(|store| {
        for mark in &copy.watermarks {
            store.upsert_watermark(mark)?;
        }
        for kept in &copy.briefings {
            let drafts: Vec<ProactiveDraft> = copy
                .drafts
                .iter()
                .filter(|d| d.briefing_id == kept.briefing.id)
                .cloned()
                .collect();
            let delivery = kept.said.as_ref().map(|text| Delivery {
                text: text.clone(),
                recommendations: kept.recommendations.clone(),
            });
            let at = kept.briefing.created_at_ms;
            if store.insert_briefing_with(&kept.briefing, &drafts, delivery.as_ref(), at)?
                && delivery.is_some()
            {
                // The chat came with the archive, so the message is already in it.
                store.settle_delivery(&kept.briefing.id, true)?;
            }
        }
        Ok(())
    });
    if let Err(error) = saved {
        tracing::warn!(%error, "proactive history of the moved bot not saved");
    }
    state.wake.notify_one();
    Ok(())
}

/// The Hub's copy learns of a changed setting, so a later move cannot undo a stop. In the
/// background: the change already holds on this machine. Returns what [reseal] does.
pub(crate) fn follow_settings(
    host: &Host,
    now: &ProactiveBotSettings,
) -> Option<tokio::sync::oneshot::Receiver<bool>> {
    if !host.bot_services().proactive.note_copied(now) {
        return None;
    }
    reseal(host)
}

/// Starts a new Hub copy, and says later whether it was completed. None without a Hub.
pub(crate) fn reseal(host: &Host) -> Option<tokio::sync::oneshot::Receiver<bool>> {
    if !crate::bot::pool::automatic(host) {
        return None;
    }
    let copy = host.clone();
    let (done, result) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let sealed = match copy.bot_runtime().begin_bot_write(&copy).await {
            Ok(write) => write.seal(&copy).await,
            Err(why) => Err(why),
        };
        if let Err(error) = &sealed {
            // The next bot write carries the settings of that moment.
            tracing::debug!(%error, "Hub copy will take the proactive settings later");
        }
        // Nobody may be waiting for it any more.
        let _ = done.send(sealed.is_ok());
    });
    host.track(&task);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::super::engine_tests::bench;
    use super::super::synthesis::tests::item;
    use super::*;
    use goat2_contracts::{ProactiveAuditOutcome, ProactiveBriefingKind};

    const RUN: &str = "https://github.com/acme/web/actions/runs/9";

    #[tokio::test]
    async fn proactive_stop_and_history_move_with_the_bot() {
        let old = bench("codex").await;
        old.settings(|s| {
            *s = Default::default();
            s.muted_repos = vec!["acme/noisy".into()];
            s.sources.watches = vec![
                serde_json::from_value(serde_json::json!({ "id": "watch_a", "terms": ["zebra"] }))
                    .unwrap(),
            ];
        });
        old.found(&[item("One", Some(RUN))]);
        let now = super::super::engine::now_ms();
        let morning = ProactiveBriefingKind::MorningBriefing;
        assert_eq!(
            old.cycle(morning, "m1", now).await,
            ProactiveAuditOutcome::Surfaced
        );
        let sent = capture(&old.host, |c| Ok(c.clone())).unwrap();
        assert!(!sent.contains("zebra"), "rules stay on their machine");

        let new = bench("codex").await;
        new.settings(|s| *s = Default::default());
        install(&new.host, sent.as_bytes()).unwrap();
        install(&new.host, sent.as_bytes()).unwrap();
        let saved = || new.host.settings_store().get().proactive_bot;
        assert_eq!(saved().muted_repos, ["acme/noisy"]);
        let store = new.store();
        assert_eq!(store.list_briefings(9).unwrap().len(), 1);
        assert_eq!(store.delivered_since(0).unwrap().len(), 1);
        assert!(new.said().is_empty(), "moved history is never said again");

        // Turned off on the old machine: off on the new one, and an old "on" never undoes it.
        old.settings(|s| s.enabled = false);
        let stop = capture(&old.host, |c| Ok(c.clone())).unwrap();
        install(&new.host, stop.as_bytes()).unwrap();
        assert!(!saved().enabled);
        install(&new.host, sent.as_bytes()).unwrap();
        assert!(!saved().enabled);
        old.host.shutdown().await;
        new.host.shutdown().await;
    }

    #[tokio::test]
    async fn proactive_copy_falls_back_to_the_settings_and_refuses_what_it_cannot_read() {
        let b = bench("codex").await;
        b.settings(|s| s.enabled = false);
        b.store();
        let sent = capture(&b.host, |_| Err("a secret in an id".into())).unwrap();
        let copy = check(sent.as_bytes()).unwrap();
        assert!(!copy.settings.enabled && copy.briefings.is_empty());
        let mut newer: serde_json::Value = serde_json::from_str(&sent).unwrap();
        newer["version"] = 2.into();
        assert!(check(&serde_json::to_vec(&newer).unwrap()).is_err());
        b.host.shutdown().await;
    }
}
