//! GOAT's own definitions (`definitions/*.json`): connectors with a fixed address, and templates that take the person's.

use super::manifest::{AuthSpec, ConnectorDefinition};
use super::service::TemplateConfig;
use super::validate::is_entra_tenant;
use super::{Gate, PackageSource, Refusal};

pub const OUTLOOK: &str = "microsoft-outlook";
pub const ONENOTE: &str = "microsoft-onenote";
pub const TEAMS: &str = "microsoft-teams";
pub const REST: &str = "generic-rest-api-key";
pub const WEBHOOK: &str = "inbound-outbound-webhook";
pub const HOME_ASSISTANT: &str = "home-assistant";

/// The host-only tool that reads a draft for its approval card.
pub const FETCH_DRAFT_TOOL: &str = "fetch_draft_for_approval";

const FIXED: [(&str, &str); 3] = [
    (
        OUTLOOK,
        include_str!("../../definitions/microsoft-outlook.json"),
    ),
    (
        ONENOTE,
        include_str!("../../definitions/microsoft-onenote.json"),
    ),
    (
        TEAMS,
        include_str!("../../definitions/microsoft-teams.json"),
    ),
];
const TEMPLATES: [(&str, &str); 3] = [
    (
        REST,
        include_str!("../../definitions/generic-rest-api-key.json"),
    ),
    (
        WEBHOOK,
        include_str!("../../definitions/inbound-outbound-webhook.json"),
    ),
    (
        HOME_ASSISTANT,
        include_str!("../../definitions/home-assistant.json"),
    ),
];

/// Whether `preset` names a template that needs the person's address.
pub fn is_template(preset: &str) -> bool {
    TEMPLATES.iter().any(|(id, _)| *id == preset)
}

/// The definition of a preset, filled in with `config`.
pub fn definition(
    preset: &str,
    config: &TemplateConfig,
) -> Result<(PackageSource, ConnectorDefinition), Refusal> {
    let refuse = |code, message: &str| Err(Refusal::new(Gate::Manifest, code, message));
    let find = |list: &[(&str, &'static str)]| {
        list.iter()
            .find(|(id, _)| *id == preset)
            .map(|(_, raw)| *raw)
    };
    let parse = |raw: &str| {
        serde_json::from_str::<ConnectorDefinition>(raw).map_err(|e| {
            Refusal::new(
                Gate::Manifest,
                "invalid_definition",
                format!("The definition cannot be read: {e}."),
            )
        })
    };
    if let Some(raw) = find(&FIXED) {
        let mut definition = parse(raw)?;
        if config.connector_id.is_some()
            || config.display_name.is_some()
            || config.base_url.is_some()
            || config.api_key_header.is_some()
        {
            return refuse(
                "config_not_supported",
                "This connector only takes a tenant.",
            );
        }
        if let (Some(chosen), AuthSpec::Microsoft { tenant, .. }) =
            (&config.tenant, &mut definition.auth)
        {
            if !is_entra_tenant(chosen) {
                return refuse(
                    "invalid_tenant",
                    "tenant must be common, organizations, consumers or a tenant ID.",
                );
            }
            tenant.clone_from(chosen);
        }
        let source = PackageSource::BuiltIn {
            preset: preset.to_owned(),
        };
        return Ok((source, definition));
    }
    let Some(raw) = find(&TEMPLATES) else {
        return refuse("unknown_preset", "There is no such connector.");
    };
    let mut definition = parse(raw)?;
    let Some(base_url) = &config.base_url else {
        return refuse(
            "connector_needs_configuration",
            "This connector needs the address of your service (baseUrl).",
        );
    };
    if config.tenant.is_some() {
        return refuse(
            "config_not_supported",
            "This connector does not take a tenant.",
        );
    }
    definition.base_url.clone_from(base_url);
    if let Some(id) = &config.connector_id {
        definition.id.clone_from(id);
    }
    if let Some(name) = &config.display_name {
        definition.display_name.clone_from(name);
    }
    if let Some(header) = &config.api_key_header {
        if preset != REST {
            return refuse(
                "config_not_supported",
                "This connector does not take a header name.",
            );
        }
        definition.auth = AuthSpec::Header {
            header: header.clone(),
            secret: "api_key".to_owned(),
        };
    }
    let source = PackageSource::Template {
        preset: preset.to_owned(),
    };
    Ok((source, definition))
}
