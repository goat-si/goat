//! A bot's default model, resolved against the live provider catalog (owner fix: the main bot's
//! default `gpt-6-astra` is not in every Codex catalog, so its composer showed no effort control).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2): `packages/shared/src/model.ts`
//! resolveSelectableModel (exact slug, then name, then catalog aliases, then the static
//! `MODEL_SLUG_ALIASES_BY_PROVIDER` table from `packages/contracts/src/model.ts:170`) and
//! `apps/web/src/modelSelection.ts` resolveAppModelSelectionForInstance (else the catalog's
//! default, else its first model). Added (owner): before the catalog default, the newest model
//! of the same family (the slug without its version, `gpt-6-astra` -> `gpt-6.2-astra`). With no
//! catalog, or a catalog without models, the selection stays and the UI shows v1's unavailable
//! state.

use goat2_contracts::ServerProviderModel;

use crate::core::Host;

/// v1 MODEL_SLUG_ALIASES_BY_PROVIDER (Codex and Cursor rows; Claude and OpenCode have none).
fn static_alias(driver: &str, slug: &str) -> Option<&'static str> {
    Some(match (driver, slug) {
        ("codex", "gpt-5-codex") => "gpt-5.4",
        ("codex", "5.4") => "gpt-5.4",
        ("codex", "5.3") => "gpt-5.3-codex",
        ("codex", "gpt-5.3") => "gpt-5.3-codex",
        ("codex", "5.3-spark") => "gpt-5.3-codex-spark",
        ("codex", "gpt-5.3-spark") => "gpt-5.3-codex-spark",
        ("cursor", "composer") => "composer-2",
        ("cursor", "composer-1.5") => "composer-1.5",
        ("cursor", "composer-1") => "composer-1.5",
        ("cursor", "opus-4.6-thinking") => "claude-opus-4-6",
        ("cursor", "opus-4.6") => "claude-opus-4-6",
        ("cursor", "sonnet-4.6-thinking") => "claude-sonnet-4-6",
        ("cursor", "sonnet-4.6") => "claude-sonnet-4-6",
        ("cursor", "opus-4.5-thinking") => "claude-opus-4-5",
        ("cursor", "opus-4.5") => "claude-opus-4-5",
        _ => return None,
    })
}

/// v1 resolveSelectableModel: the catalog model the selection names, if any.
pub fn selectable(models: &[ServerProviderModel], driver: &str, selected: &str) -> Option<String> {
    let wanted = selected.trim();
    if wanted.is_empty() {
        return None;
    }
    let lower = wanted.to_lowercase();
    models
        .iter()
        .find(|m| m.slug == wanted)
        .or_else(|| models.iter().find(|m| m.name.to_lowercase() == lower))
        .or_else(|| {
            models.iter().find(|m| {
                m.aliases
                    .as_ref()
                    .is_some_and(|a| a.iter().any(|x| x.to_lowercase() == lower))
            })
        })
        .or_else(|| {
            let normalized = static_alias(driver, wanted)?;
            models.iter().find(|m| m.slug == normalized)
        })
        .map(|m| m.slug.clone())
}

/// A slug's family (its words without version numbers) and its version.
fn family(slug: &str) -> (String, Vec<u32>) {
    let mut words = Vec::new();
    let mut version = Vec::new();
    for word in slug.split('-') {
        let parts: Option<Vec<u32>> = word.split('.').map(|p| p.parse().ok()).collect();
        match parts {
            Some(nums) if !word.is_empty() && version.is_empty() => version = nums,
            _ => words.push(word),
        }
    }
    (words.join("-"), version)
}

/// The newest catalog model of the selection's family (owner fix).
pub fn same_family(models: &[ServerProviderModel], selected: &str) -> Option<String> {
    let (want, version) = family(selected.trim());
    if version.is_empty() || want.is_empty() {
        return None;
    }
    models
        .iter()
        .map(|m| (family(&m.slug), &m.slug))
        .filter(|((f, v), _)| *f == want && !v.is_empty())
        .max_by(|((_, a), _), ((_, b), _)| a.cmp(b))
        .map(|(_, slug)| slug.clone())
}

/// The model a selection runs as in this catalog; None = nothing fits (keep it, shown unavailable).
pub fn resolve(models: &[ServerProviderModel], driver: &str, selected: &str) -> Option<String> {
    selectable(models, driver, selected)
        .or_else(|| same_family(models, selected))
        .or_else(|| {
            models
                .iter()
                .find(|m| m.is_default == Some(true))
                .or_else(|| models.first())
                .map(|m| m.slug.clone())
        })
}

/// Point every bot whose default model is missing from its provider's catalog at the model it
/// resolves to: the profile's default and the bot thread's selection (when the thread still runs
/// the old default; a model a person picked on the thread is left alone).
pub(crate) fn reconcile(host: &Host) {
    let Some(list) = host.inner.providers.current() else {
        return;
    };
    for bot in host.bots_snapshot() {
        let selection = &bot.default_model_selection;
        let Some(entry) = list.iter().find(|e| e.instance_id == selection.instance_id) else {
            continue;
        };
        let models = &entry.probe.models;
        if models.is_empty() {
            continue;
        }
        let Some(model) = resolve(models, &entry.driver, &selection.model) else {
            continue;
        };
        if model == selection.model {
            continue;
        }
        let old = selection.clone();
        let mut next = old.clone();
        next.model = model.clone();
        // The bot thread first, decided on its current card: only while it still runs exactly
        // the old default (a model or options a person picked since stay).
        let thread = &bot.session_thread_id;
        let moved = host.append_decided(thread, |card| {
            if card.engine.model_selection == old {
                vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(next.clone()),
                        ..Default::default()
                    },
                ))]
            } else {
                Vec::new()
            }
        });
        if let Err(err) = moved {
            // The profile keeps the old default, so the next catalog change tries again.
            tracing::warn!(%thread, %err, "bot thread model not updated");
            continue;
        }
        // Then the profile, only while it still holds the same old default.
        let updated = super::registry::update_bot_if(host, &bot.bot_id, |b| {
            if b.default_model_selection != old {
                return false;
            }
            b.default_model_selection = next.clone();
            true
        });
        if let Err(err) = updated {
            tracing::warn!(bot = %bot.bot_id, %err, "bot default model not updated");
            continue;
        }
        let old = old.model;
        tracing::info!(bot = %bot.bot_id, from = %old, to = %model, "bot default model resolved against the catalog");
    }
}

/// [reconcile] under the host's command lock, so it never interleaves with update_bot,
/// change_thread or create_bot (every model change of a bot is one serialized step).
async fn reconcile_locked(host: &Host) {
    let _commands = host.inner.command_lock.lock().await;
    reconcile(host);
}

/// Reconcile once soon (a bot was created after the catalog was published).
pub(crate) fn request(host: &Host) {
    let h = host.clone();
    let task = tokio::spawn(async move { reconcile_locked(&h).await });
    host.track(&task);
}

/// Reconcile now and whenever the provider list changes.
pub(crate) fn start(host: &Host) {
    // Subscribed first, so a list published during the first pass is not missed.
    let mut rx = host.inner.providers.subscribe();
    let h = host.clone();
    let task = tokio::spawn(async move {
        reconcile_locked(&h).await;
        while rx.changed().await.is_ok() {
            reconcile_locked(&h).await;
        }
    });
    host.track(&task);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(slug: &str, default: bool) -> ServerProviderModel {
        serde_json::from_value(serde_json::json!({
            "slug": slug, "name": slug.to_uppercase(), "isCustom": false, "isDefault": default, "capabilities": null
        }))
        .unwrap()
    }

    #[test]
    fn resolves_like_v1_then_by_family_then_default() {
        let catalog = vec![
            m("gpt-6.1-terra", true),
            m("gpt-6.2-astra", false),
            m("gpt-6.1-astra", false),
        ];
        assert_eq!(
            resolve(&catalog, "codex", "gpt-6.1-terra").as_deref(),
            Some("gpt-6.1-terra")
        );
        assert_eq!(
            resolve(&catalog, "codex", "GPT-6.2-ASTRA").as_deref(),
            Some("gpt-6.2-astra"),
            "by name"
        );
        assert_eq!(
            resolve(&catalog, "codex", "gpt-6-astra").as_deref(),
            Some("gpt-6.2-astra"),
            "newest of the family"
        );
        assert_eq!(
            resolve(&catalog, "codex", "gpt-5.5").as_deref(),
            Some("gpt-6.1-terra"),
            "catalog default"
        );
        assert_eq!(
            resolve(&[], "codex", "gpt-6-astra"),
            None,
            "no catalog: keep, shown unavailable"
        );
        let cursor = vec![m("composer-2", false), m("claude-opus-4-6", true)];
        assert_eq!(
            resolve(&cursor, "cursor", "composer").as_deref(),
            Some("composer-2"),
            "v1 Cursor alias"
        );
        let aliased = vec![m("gpt-5.4", false)];
        assert_eq!(
            resolve(&aliased, "codex", "gpt-5-codex").as_deref(),
            Some("gpt-5.4"),
            "v1 static alias"
        );
    }

    #[test]
    fn families() {
        assert_eq!(family("gpt-6.2-astra"), ("gpt-astra".into(), vec![6, 2]));
        assert_eq!(
            family("gpt-5.3-codex-spark"),
            ("gpt-codex-spark".into(), vec![5, 3])
        );
        assert_eq!(family("composer"), ("composer".into(), vec![]));
    }
}
