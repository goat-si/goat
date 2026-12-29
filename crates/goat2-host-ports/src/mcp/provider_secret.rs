//! Pure deterministic binding helpers for v2 remote provider secret delivery (`secret_envelopes/2`
//! + `ui_remote_panels.provider_secret_envelope/1`).
//!
//! Both sender and target derive the exact same `destination_origin` and `config_revision` from
//! the target's authoritative `ServerProviderEntry` and active auth flow so any configuration
//! change or flow replacement fails closed at `submit_bound` and again inside the commit write.

use goat2_contracts::{ProviderAuthInteraction, ProviderAuthPhase, ServerProviderEntry};
use goat2_host_secrets::requests::normalize_secret_origin;
use sha2::{Digest, Sha256};

/// Validated target interaction details extracted from an active provider auth flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProviderSecretInteraction {
    pub interaction_id: String,
    pub field: String,
    pub terminal: bool,
    pub destination_origin: String,
    pub config_revision: u64,
}

/// Canonical destination origin for a provider's credential/API-key flow.
///
/// Always returns a normalized `https://` (or loopback `http://`) origin checked by
/// [normalize_secret_origin], never an untrusted caller-supplied string.
pub fn provider_secret_destination_origin(
    entry: &ServerProviderEntry,
) -> Result<String, &'static str> {
    let candidate = match entry.driver.as_str() {
        "codex" => Some("https://api.openai.com"),
        "claudeAgent" => Some("https://api.anthropic.com"),
        "antigravity" => Some("https://generativelanguage.googleapis.com"),
        "grok" => Some("https://api.x.ai"),
        "muse" => Some("https://api.meta.ai"),
        _ => None,
    };
    if let Some(origin) = candidate
        && let Some(normalized) = normalize_secret_origin(origin)
    {
        return Ok(normalized);
    }
    if let Some(flow) = &entry.auth_flow
        && let Some(ProviderAuthInteraction::Browser { url, .. }) =
            flow.interaction.as_ref().and_then(Option::as_ref)
        && let Some(normalized) = normalize_secret_origin(url)
    {
        return Ok(normalized);
    }
    // Loopback fallback only for local-only providers (e.g. local/replay test providers) whose
    // configured driver has no external API endpoint; remote untrusted origins are never invented.
    if entry.driver == "replay" {
        return normalize_secret_origin("http://127.0.0.1")
            .ok_or("could not normalize loopback origin");
    }
    Err("provider has no verified canonical destination origin for sealed credential delivery")
}

/// Durable deterministic 64-bit revision for a provider instance's credential target.
///
/// Changes whenever the instance id, driver, ACP agent id, enabled state, destination origin,
/// active flow id, or interaction id changes.
pub fn provider_secret_config_revision(
    entry: &ServerProviderEntry,
    flow_id: &str,
    interaction_id: &str,
    destination_origin: &str,
) -> u64 {
    let mut hasher = Sha256::new();
    let mut feed = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    feed(b"goat2-provider-secret-rev-v2");
    feed(entry.instance_id.as_str().as_bytes());
    feed(entry.driver.as_bytes());
    feed(entry.acp_agent_id.as_deref().unwrap_or("").as_bytes());
    feed(&[u8::from(entry.enabled)]);
    feed(flow_id.as_bytes());
    feed(interaction_id.as_bytes());
    feed(destination_origin.as_bytes());
    feed(&(entry.config.len() as u64).to_le_bytes());
    for name in &entry.config {
        feed(name.as_bytes());
    }
    feed(&(entry.environment.len() as u64).to_le_bytes());
    for name in &entry.environment {
        feed(name.as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(out)
}

/// Resolves and validates an active provider credential or terminal interaction on `entry`.
pub fn resolve_active_provider_secret_interaction(
    entry: &ServerProviderEntry,
    flow_id: &str,
    requested_interaction_id: Option<&str>,
    requested_field: Option<&str>,
    terminal: bool,
) -> Result<ResolvedProviderSecretInteraction, &'static str> {
    let flow = entry
        .auth_flow
        .as_ref()
        .filter(|f| {
            f.flow_id.as_deref() == Some(flow_id)
                && matches!(
                    f.phase,
                    ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting
                )
        })
        .ok_or("no active sign-in flow matching flowId on target provider")?;
    let interaction = flow
        .interaction
        .as_ref()
        .and_then(Option::as_ref)
        .ok_or("active sign-in flow has no pending credential or terminal prompt")?;
    let (interaction_id, field) = match (terminal, interaction) {
        (false, ProviderAuthInteraction::Credentials { id, fields, .. }) => {
            if let Some(req_id) = requested_interaction_id.filter(|s| !s.trim().is_empty())
                && req_id != id
            {
                return Err("interactionId does not match the active credentials prompt");
            }
            let chosen_field = if let Some(req_field) =
                requested_field.filter(|s| !s.trim().is_empty())
            {
                if !fields.iter().any(|f| f.name == req_field) {
                    return Err("fieldName is not requested by the active credentials prompt");
                }
                req_field.to_owned()
            } else if fields.len() == 1 {
                fields[0].name.clone()
            } else {
                return Err("fieldName is required when multiple credential fields are prompted");
            };
            (id.clone(), chosen_field)
        }
        (true, ProviderAuthInteraction::Terminal { id, .. }) => {
            if let Some(req_id) = requested_interaction_id.filter(|s| !s.trim().is_empty())
                && req_id != id
            {
                return Err("interactionId does not match the active terminal prompt");
            }
            (id.clone(), "terminal".to_owned())
        }
        _ => {
            return Err("active provider interaction does not match the requested secret kind");
        }
    };
    let destination_origin = provider_secret_destination_origin(entry)?;
    let config_revision =
        provider_secret_config_revision(entry, flow_id, &interaction_id, &destination_origin);
    Ok(ResolvedProviderSecretInteraction {
        interaction_id,
        field,
        terminal,
        destination_origin,
        config_revision,
    })
}

/// Computes a non-zero SHA-256 `approval_offer_hash` binding the offer id, target node, caller
/// thread, sink parameters, config revision, and caller policy.
#[allow(
    clippy::too_many_arguments,
    reason = "Explicit positional parameters keep every domain-separated hash input visible at call sites"
)]
pub fn compute_provider_secret_approval_hash(
    offer_id: &str,
    target_node_id: &str,
    caller_thread_id: &str,
    instance_id: &str,
    flow_id: &str,
    interaction_id: &str,
    field: &str,
    destination_origin: &str,
    config_revision: u64,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    let mut feed = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    feed(b"goat2-provider-secret-approval-v2");
    feed(offer_id.as_bytes());
    feed(target_node_id.as_bytes());
    feed(caller_thread_id.as_bytes());
    feed(instance_id.as_bytes());
    feed(flow_id.as_bytes());
    feed(interaction_id.as_bytes());
    feed(field.as_bytes());
    feed(destination_origin.as_bytes());
    feed(&config_revision.to_le_bytes());
    hasher.finalize().into()
}
