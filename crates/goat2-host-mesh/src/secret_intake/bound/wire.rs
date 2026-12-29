//! Between the version 2 wire types and the plain fields of the sealing module, and the rules for a [Binding].

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{
    SealedSecretEnvelopeV2, SecretAllowedCallers, SecretDurability, SecretEnvelopeMetaV2,
    SecretIntakeOfferV2, SecretSink, is_loopback_callback_uri,
};
use goat2_host_secrets::requests::{is_exact_https_url, normalize_secret_origin};
use goat2_pen_proto::secret_seal::SealError;
use goat2_pen_proto::secret_seal::v2::{
    AllowedCallers, Binding, Durability, Envelope, Meta, Offer, Sink,
};

use crate::secret_intake::wire::field;

/// Whether this host may offer it. An approval hash of zeros is one that nobody computed.
pub(super) fn is_valid(binding: &Binding) -> bool {
    let named = |ids: &[&String]| ids.iter().all(|id| !id.trim().is_empty());
    let sink = match &binding.sink {
        Sink::ProviderCredential {
            instance_id,
            flow_id,
            interaction_id,
            field,
            destination_origin,
        } => named(&[instance_id, flow_id, interaction_id, field]) && is_origin(destination_origin),
        Sink::McpEnvSecret {
            server_id, env_key, ..
        } => named(&[server_id]) && is_env_key(env_key),
        Sink::OAuthCallback {
            flow_id,
            redirect_uri,
            ..
        } => {
            named(&[flow_id])
                && (is_exact_https_url(redirect_uri) || is_loopback_callback_uri(redirect_uri))
        }
        Sink::ConnectorSecret {
            connector_id,
            field,
            destination_origin,
        } => named(&[connector_id, field]) && is_origin(destination_origin),
        Sink::BrowserFill { origin, .. } => is_origin(origin),
    };
    let callers = match &binding.allowed_callers {
        AllowedCallers::PersonStarted => true,
        AllowedCallers::NamedBots(bots) => {
            !bots.is_empty() && bots.iter().all(|bot| !bot.trim().is_empty())
        }
    };
    sink && callers && named(&[&binding.offer_id]) && binding.approval_offer_hash != [0; 32]
}

/// https, or http on this computer, in the one spelling that a person compares.
fn is_origin(origin: &str) -> bool {
    normalize_secret_origin(origin).as_deref() == Some(origin)
}

fn is_env_key(key: &str) -> bool {
    key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && key.bytes().next().is_some_and(|b| !b.is_ascii_digit())
}

pub(super) fn text(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn offer_from_wire(offer: &SecretIntakeOfferV2) -> Result<Offer, SealError> {
    Ok(Offer {
        meta: plain_meta(&offer.meta)?,
        host_sign_pub: field(&offer.host_sign_pub)?,
        host_sig: field(&offer.host_sig)?,
    })
}

pub fn envelope_to_wire(envelope: &Envelope) -> SealedSecretEnvelopeV2 {
    let meta = &envelope.meta;
    let binding = &meta.binding;
    SealedSecretEnvelopeV2 {
        meta: SecretEnvelopeMetaV2 {
            version: meta.version,
            suite: meta.suite.clone(),
            host_id: meta.host_id.clone(),
            offer_id: binding.offer_id.clone(),
            approval_offer_hash: text(binding.approval_offer_hash),
            sink: wire_sink(&binding.sink),
            config_revision: binding.config_revision,
            durability: durability_to_wire(binding.durability),
            allowed_callers: allowed_callers_to_wire(&binding.allowed_callers),
            nonce: text(meta.nonce),
            boot_id: text(meta.boot_id),
            expires_at_ms: meta.expires_at_ms,
            intake_pub: text(meta.intake_pub),
        },
        device_id: envelope.device_id.clone(),
        device_key_id: text(envelope.device_key_id),
        ephemeral_pub: text(envelope.ephemeral_pub),
        nonce: text(envelope.nonce),
        ciphertext: text(&envelope.ciphertext),
        device_sig: text(envelope.device_sig),
    }
}

pub fn durability_from_wire(durability: SecretDurability) -> Durability {
    match durability {
        SecretDurability::Once => Durability::Once,
        SecretDurability::Run => Durability::Run,
        SecretDurability::Keep => Durability::Keep,
    }
}

pub fn durability_to_wire(durability: Durability) -> SecretDurability {
    match durability {
        Durability::Once => SecretDurability::Once,
        Durability::Run => SecretDurability::Run,
        Durability::Keep => SecretDurability::Keep,
    }
}

pub fn allowed_callers_from_wire(callers: &SecretAllowedCallers) -> AllowedCallers {
    match callers {
        SecretAllowedCallers::PersonStarted {} => AllowedCallers::PersonStarted,
        SecretAllowedCallers::NamedBots { bot_ids } => AllowedCallers::NamedBots(bot_ids.clone()),
    }
}

pub fn allowed_callers_to_wire(callers: &AllowedCallers) -> SecretAllowedCallers {
    match callers {
        AllowedCallers::PersonStarted => SecretAllowedCallers::PersonStarted {},
        AllowedCallers::NamedBots(bot_ids) => SecretAllowedCallers::NamedBots {
            bot_ids: bot_ids.clone(),
        },
    }
}

pub fn hash32_from_wire(encoded: &str) -> Result<[u8; 32], SealError> {
    field(encoded)
}

pub fn hash32_to_wire(bytes: [u8; 32]) -> String {
    text(bytes)
}

pub(super) fn offer(offer: &Offer) -> SecretIntakeOfferV2 {
    let meta = &offer.meta;
    let binding = &meta.binding;
    SecretIntakeOfferV2 {
        meta: SecretEnvelopeMetaV2 {
            version: meta.version,
            suite: meta.suite.clone(),
            host_id: meta.host_id.clone(),
            offer_id: binding.offer_id.clone(),
            approval_offer_hash: text(binding.approval_offer_hash),
            sink: wire_sink(&binding.sink),
            config_revision: binding.config_revision,
            durability: match binding.durability {
                Durability::Once => SecretDurability::Once,
                Durability::Run => SecretDurability::Run,
                Durability::Keep => SecretDurability::Keep,
            },
            allowed_callers: match &binding.allowed_callers {
                AllowedCallers::PersonStarted => SecretAllowedCallers::PersonStarted {},
                AllowedCallers::NamedBots(bots) => SecretAllowedCallers::NamedBots {
                    bot_ids: bots.clone(),
                },
            },
            nonce: text(meta.nonce),
            boot_id: text(meta.boot_id),
            expires_at_ms: meta.expires_at_ms,
            intake_pub: text(meta.intake_pub),
        },
        host_sign_pub: text(offer.host_sign_pub),
        host_sig: text(offer.host_sig),
    }
}

pub(super) fn envelope(sealed: &SealedSecretEnvelopeV2) -> Result<Envelope, SealError> {
    Ok(Envelope {
        meta: plain_meta(&sealed.meta)?,
        device_id: sealed.device_id.clone(),
        device_key_id: field(&sealed.device_key_id)?,
        ephemeral_pub: field(&sealed.ephemeral_pub)?,
        nonce: field(&sealed.nonce)?,
        ciphertext: URL_SAFE_NO_PAD
            .decode(&sealed.ciphertext)
            .map_err(|_| SealError::Malformed)?,
        device_sig: field(&sealed.device_sig)?,
    })
}

pub(super) fn plain_meta(meta: &SecretEnvelopeMetaV2) -> Result<Meta, SealError> {
    Ok(Meta {
        version: meta.version,
        suite: meta.suite.clone(),
        host_id: meta.host_id.clone(),
        binding: Binding {
            offer_id: meta.offer_id.clone(),
            approval_offer_hash: field(&meta.approval_offer_hash)?,
            sink: plain_sink(&meta.sink)?,
            config_revision: meta.config_revision,
            durability: match meta.durability {
                SecretDurability::Once => Durability::Once,
                SecretDurability::Run => Durability::Run,
                SecretDurability::Keep => Durability::Keep,
            },
            allowed_callers: match &meta.allowed_callers {
                SecretAllowedCallers::PersonStarted {} => AllowedCallers::PersonStarted,
                SecretAllowedCallers::NamedBots { bot_ids } => {
                    AllowedCallers::NamedBots(bot_ids.clone())
                }
            },
        },
        nonce: field(&meta.nonce)?,
        boot_id: field(&meta.boot_id)?,
        expires_at_ms: meta.expires_at_ms,
        intake_pub: field(&meta.intake_pub)?,
    })
}

fn wire_sink(sink: &Sink) -> SecretSink {
    match sink.clone() {
        Sink::ProviderCredential {
            instance_id,
            flow_id,
            interaction_id,
            field,
            destination_origin,
        } => SecretSink::ProviderCredential {
            instance_id,
            flow_id,
            interaction_id,
            field,
            destination_origin,
        },
        Sink::McpEnvSecret {
            server_id,
            env_key,
            executable_sha256,
            argv_sha256,
        } => SecretSink::McpEnvSecret {
            server_id,
            env_key,
            executable_sha256: text(executable_sha256),
            argv_sha256: text(argv_sha256),
        },
        Sink::OAuthCallback {
            flow_id,
            state_hash,
            redirect_uri,
        } => SecretSink::OAuthCallback {
            flow_id,
            state_hash: text(state_hash),
            redirect_uri,
        },
        Sink::ConnectorSecret {
            connector_id,
            field,
            destination_origin,
        } => SecretSink::ConnectorSecret {
            connector_id,
            field,
            destination_origin,
        },
        Sink::BrowserFill { origin, field_hint } => SecretSink::BrowserFill { origin, field_hint },
    }
}

fn plain_sink(sink: &SecretSink) -> Result<Sink, SealError> {
    Ok(match sink.clone() {
        SecretSink::ProviderCredential {
            instance_id,
            flow_id,
            interaction_id,
            field,
            destination_origin,
        } => Sink::ProviderCredential {
            instance_id,
            flow_id,
            interaction_id,
            field,
            destination_origin,
        },
        SecretSink::McpEnvSecret {
            server_id,
            env_key,
            executable_sha256,
            argv_sha256,
        } => Sink::McpEnvSecret {
            server_id,
            env_key,
            executable_sha256: field(&executable_sha256)?,
            argv_sha256: field(&argv_sha256)?,
        },
        SecretSink::OAuthCallback {
            flow_id,
            state_hash,
            redirect_uri,
        } => Sink::OAuthCallback {
            flow_id,
            state_hash: field(&state_hash)?,
            redirect_uri,
        },
        SecretSink::ConnectorSecret {
            connector_id,
            field,
            destination_origin,
        } => Sink::ConnectorSecret {
            connector_id,
            field,
            destination_origin,
        },
        SecretSink::BrowserFill { origin, field_hint } => Sink::BrowserFill { origin, field_hint },
    })
}
