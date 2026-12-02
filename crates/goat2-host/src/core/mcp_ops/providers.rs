//! MCP `provider.list` handler and provider secret redaction helpers.

use goat2_contracts::ThreadKind;
use serde_json::json;

use super::helpers::err;
use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

fn provider_redact(text: &str, secrets: &[String]) -> String {
    let mut result = text.to_owned();
    // Longer values first prevent a shorter value from exposing a suffix of another secret.
    for secret in secrets {
        result = result.replace(secret, crate::secrets::redact::replacement());
    }
    crate::secrets::redact::redact_text(&result)
}

fn redact_provider_value(value: &mut serde_json::Value, secrets: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = provider_redact(text, secrets),
        serde_json::Value::Array(values) => values
            .iter_mut()
            .for_each(|v| redact_provider_value(v, secrets)),
        serde_json::Value::Object(values) => values
            .values_mut()
            .for_each(|v| redact_provider_value(v, secrets)),
        _ => {}
    }
}

impl Host {
    pub(super) async fn op_provider_list(
        &self,
        caller: &Caller,
        args: crate::api::ProviderListArgs,
    ) -> SurfaceResult {
        use goat2_contracts::{
            ProviderOptionDescriptor, ServerProviderAuthStatus, ServerProviderState,
        };

        let search = match args.search.as_deref() {
            Some(value) if value.trim().is_empty() || value.trim().encode_utf16().count() > 200 => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "search must contain 1 to 200 characters",
                );
            }
            Some(value) => value.trim().to_lowercase(),
            None => String::new(),
        };
        let Some(card) = self.inner.store.card(&caller.thread_id) else {
            return err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            );
        };
        let Some(providers) = self.inner.providers.current() else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "providers_unavailable",
                "Provider catalog is not available yet",
                true,
            );
        };
        // Stored provider secrets. Values of at least MIN_SECRET_CHARS are redacted as
        // substrings everywhere in the answer. Shorter ones (saved before saves refused them)
        // would corrupt normal text as needles, so they are masked per field instead: a model,
        // option, choice or inherited value whose whole id, label or value EQUALS one is left
        // out (exact equality, never substrings), so a short secret is never echoed verbatim.
        let (mut secrets, short): (Vec<_>, Vec<_>) = self
            .inner
            .providers
            .redaction_values()
            .into_iter()
            .partition(|value| value.chars().count() >= crate::providers::MIN_SECRET_CHARS);
        secrets.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
        let safe = |value: &str| {
            !short.iter().any(|s| s == value) && provider_redact(value, &secrets) == value
        };
        let inherited = &card.engine.model_selection;
        let descriptors = providers
            .iter()
            .find(|p| p.instance_id == inherited.instance_id)
            .and_then(|p| p.probe.models.iter().find(|m| m.slug == inherited.model))
            .and_then(|m| m.capabilities.as_ref())
            .and_then(|c| c.option_descriptors.as_ref());
        let inherited_options: Vec<_> = inherited
            .options
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|selection| {
                if !safe(&selection.id) || matches!(&selection.value, goat2_contracts::ProviderOptionSelectionValue::Text(value) if !safe(value)) { return false; }
                descriptors.is_some_and(|descriptors| {
                    descriptors.iter().any(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, .. }
                        | ProviderOptionDescriptor::Boolean { id, .. } => id == &selection.id,
                    })
                })
            })
            .collect();
        let terms: Vec<_> = search.split_whitespace().collect();
        let rows: Vec<_> = providers.iter().filter(|provider| safe(provider.instance_id.as_str()) && safe(&provider.driver)).map(|provider| {
            let display_name = provider
                .display_name
                .as_deref()
                .filter(|name| !short.iter().any(|s| s == *name))
                .map(|name| provider_redact(name, &secrets));
            let provider_text = format!("{} {} {}", provider.instance_id, provider.driver, display_name.as_deref().unwrap_or("")).to_lowercase();
            let provider_words: Vec<_> = provider_text.split(|c: char| !c.is_alphanumeric()).chain(provider_text.split_whitespace()).collect();
            let model_safe = |model: &goat2_contracts::ServerProviderModel| {
                safe(&model.slug) && !short.iter().any(|s| s == &model.name)
            };
            let model_text = |model: &goat2_contracts::ServerProviderModel| {
                let name = provider_redact(&model.name, &secrets);
                let sub = model
                    .sub_provider
                    .as_deref()
                    .filter(|sp| !short.iter().any(|s| s == *sp))
                    .map(|sp| provider_redact(sp, &secrets))
                    .unwrap_or_default();
                format!("{} {} {}", model.slug, name, sub).to_lowercase()
            };
            let model_terms: Vec<_> = terms.iter().copied().filter(|term| {
                !provider_words.contains(term) && (!provider_text.contains(term) || provider.probe.models.iter().any(|model| model_safe(model) && model_text(model).contains(term)))
            }).collect();
            let mut listed = Vec::new();
            let mut omitted = if model_terms.is_empty() {
                let full = matches!(provider.driver.as_str(), "codex" | "claudeAgent" | "muse" | "grok");
                let mut current = 0;
                for model in &provider.probe.models {
                    let show_current = if model.is_legacy.unwrap_or(false) { false } else { current += 1; full || current <= 8 };
                    if show_current || model.is_custom || (provider.instance_id == inherited.instance_id && model.slug == inherited.model) {
                        listed.push(model);
                    }
                }
                provider.probe.models.len() - listed.len()
            } else {
                let matches: Vec<_> = provider.probe.models.iter().filter(|model| model_safe(model) && model_terms.iter().all(|term| model_text(model).contains(term))).collect();
                let exact = |model: &&goat2_contracts::ServerProviderModel| terms.iter().any(|term| model.slug.to_lowercase() == *term);
                listed.extend(matches.iter().copied().filter(exact));
                listed.extend(matches.iter().copied().filter(|model| !exact(model)).take(8));
                matches.len() - listed.len()
            };
            let before = listed.len();
            // The label is redacted as text below; a label equal to a short secret drops the model.
            listed.retain(|model| model_safe(model));
            omitted += before - listed.len();
            let models: Vec<_> = listed.iter().map(|model| {
                let mut row = json!({"id": model.slug});
                if model.name.to_lowercase() != model.slug.to_lowercase() { row["label"] = json!(model.name); }
                if model.is_custom { row["custom"] = json!(true); }
                if let Some(descriptors) = model.capabilities.as_ref().and_then(|c| c.option_descriptors.as_ref()).filter(|d| !d.is_empty()) {
                    let options: Vec<_> = descriptors.iter().filter(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, options, .. } => safe(id) && options.iter().all(|choice| safe(&choice.id)),
                        ProviderOptionDescriptor::Boolean { id, .. } => safe(id),
                    }).map(|descriptor| match descriptor {
                        ProviderOptionDescriptor::Select { id, options, current_value, .. } => {
                            let mut value = json!({"id": id, "values": options.iter().map(|choice| &choice.id).collect::<Vec<_>>()});
                            if let Some(default) = current_value.as_ref().filter(|v| !v.is_empty() && options.iter().any(|choice| &choice.id == *v)).or_else(|| options.iter().find(|choice| choice.is_default == Some(true)).map(|choice| &choice.id)) { value["default"] = json!(default); }
                            value
                        }
                        ProviderOptionDescriptor::Boolean { id, current_value, .. } => {
                            let mut value = json!({"id": id, "values": [false, true]});
                            if let Some(default) = current_value { value["default"] = json!(default); }
                            value
                        }
                    }).collect();
                    row["options"] = json!(options);
                }
                row
            }).collect();
            let mut constraints = Vec::new();
            if self.inner.providers.check_listed(provider.instance_id.as_str()).is_err() { constraints.push("Provider instance is not available."); }
            if !provider.enabled { constraints.push("Provider instance is disabled."); }
            else {
                if self.inner.providers.factory_for_start(provider.instance_id.as_str()).is_err() { constraints.push("Provider driver is unavailable."); }
                if !provider.probe.installed { constraints.push("Provider executable is not installed."); }
                if provider.probe.status != ServerProviderState::Ready { constraints.push("Provider is not ready."); }
                if provider.probe.auth.status == ServerProviderAuthStatus::Unauthenticated { constraints.push("Provider is not authenticated."); }
            }
            if caller.kind == ThreadKind::Worker { constraints.push("A worker thread cannot start children."); }
            let can_run = constraints.is_empty();
            let mut row = json!({
                "providerInstanceId": provider.instance_id, "driverKind": provider.driver,
                "displayName": display_name, "models": models,
                "executionLocation": provider.capabilities.sessions.execution_location,
                "followUp": {"supported": provider.capabilities.sessions.follow_up.supported},
                "canRunChildTask": can_run, "canRunCrossProviderChildTask": can_run,
                "constraints": constraints,
            });
            if let Some(raw_reason) = &provider.capabilities.sessions.follow_up.reason
                && !short.iter().any(|s| s == raw_reason)
            {
                // Redact stored secrets first (before generic log redaction can chop them and
                // before truncation can cut through a secret and leave a prefix).
                let reason = crate::worktree::redact::redact_log_text(&provider_redact(
                    raw_reason, &secrets,
                ));
                let mut units = 0;
                let reason: String = reason
                    .chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= 1000
                    })
                    .collect();
                if !short.contains(&reason) {
                    row["followUp"]["reason"] = json!(reason);
                }
            }
            if omitted > 0 { row["omittedModels"] = json!(omitted); }
            row
        }).collect();
        let mut answer = json!({
            "parentThreadId": card.id,
            "inheritedProviderInstanceId": safe(inherited.instance_id.as_str()).then_some(&inherited.instance_id),
            "inheritedModel": safe(&inherited.model).then_some(&inherited.model),
            "inheritedOptions": inherited_options,
            "runtimeMode": card.engine.runtime_mode,
            "interactionMode": "default",
            "providers": rows,
            "features": {"appOwnedSubagents": true, "asyncPolling": true, "cancellation": false,
                "batchThreadCreation": false, "threadManagement": true, "incrementalThreadRead": false,
                "scheduledTasks": false, "maxBatchThreads": 0, "taskForceStop": false}
        });
        redact_provider_value(&mut answer, &secrets);
        SurfaceResult::ok(answer)
    }
}
