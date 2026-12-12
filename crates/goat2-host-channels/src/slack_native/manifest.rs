//! Slack app manifest generation, mirroring `slack/manifest.ts`.
use super::validate::{js_trim, utf16_len};
use serde::Serialize;

const DEFAULT_DESCRIPTION: &str =
    "Runs your GOAT coding agents from Slack: ask in a DM or mention it in a thread.";
const MIN_SCOPES: &[&str] = &[
    "app_mentions:read",
    "channels:history",
    "chat:write",
    "groups:history",
    "im:history",
    "im:read",
    "im:write",
];
const REC_SCOPES: &[&str] = &[
    "app_mentions:read",
    "assistant:write",
    "channels:history",
    "channels:join",
    "channels:read",
    "chat:write",
    "chat:write.customize",
    "chat:write.public",
    "files:read",
    "groups:history",
    "groups:read",
    "im:history",
    "im:read",
    "im:write",
    "mpim:history",
    "mpim:read",
    "reactions:write",
    "team:read",
    "users:read",
    "users:read.email",
];
const MIN_EVENTS: &[&str] = &[
    "app_mention",
    "app_uninstalled",
    "message.im",
    "tokens_revoked",
];
const REC_EVENTS: &[&str] = &[
    "agent_session_stopped",
    "app_home_opened",
    "app_mention",
    "app_uninstalled",
    "assistant_thread_started",
    "message.channels",
    "message.groups",
    "message.im",
    "message.mpim",
    "tokens_revoked",
];

/// Profile from `SlackManifestProfile` in `manifest.ts`.
#[derive(Debug, Clone, PartialEq)]
pub enum ManifestProfile {
    Recommended,
    Minimal,
}
/// Input to `buildSlackAppManifest` in `manifest.ts`.
#[derive(Debug, Clone)]
pub struct ManifestOptions {
    pub app_name: String,
    pub description: Option<String>,
    pub bot_display_name: Option<String>,
    pub agent_description: Option<String>,
    pub background_color: Option<String>,
    pub profile: ManifestProfile,
}
/// Manifest object returned by `buildSlackAppManifest`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlackAppManifest {
    _metadata: Metadata,
    display_information: Display,
    features: Features,
    oauth_config: OAuth,
    settings: Settings,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Metadata {
    major_version: u8,
    minor_version: u8,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Display {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    background_color: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Features {
    app_home: AppHome,
    bot_user: BotUser,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_view: Option<AgentView>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct AppHome {
    home_tab_enabled: bool,
    messages_tab_enabled: bool,
    messages_tab_read_only_enabled: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct BotUser {
    display_name: String,
    always_online: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct AgentView {
    agent_description: String,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct OAuth {
    scopes: Scopes,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Scopes {
    bot: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Settings {
    event_subscriptions: Events,
    interactivity: Interactivity,
    org_deploy_enabled: bool,
    socket_mode_enabled: bool,
    token_rotation_enabled: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Events {
    bot_events: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Interactivity {
    is_enabled: bool,
}
fn required(field: &str, text: &str, limit: usize) -> Result<String, String> {
    let value = js_trim(text);
    if value.is_empty() || utf16_len(value) > limit {
        return Err(format!("{field} must be 1-{limit} characters"));
    }
    Ok(value.to_owned())
}
/// Builds the manifest with the same validation as `buildSlackAppManifest`.
pub fn build_slack_app_manifest(o: &ManifestOptions) -> Result<SlackAppManifest, String> {
    let name = required("appName", &o.app_name, 35)?;
    let bot_name = required(
        "botDisplayName",
        o.bot_display_name.as_deref().unwrap_or(&name),
        80,
    )?;
    let description = o
        .description
        .as_deref()
        .map(|v| required("description", v, 139))
        .transpose()?;
    if let Some(color) = &o.background_color
        && (color.len() != 7
            || !color.starts_with('#')
            || !color.bytes().skip(1).all(|b| b.is_ascii_hexdigit()))
    {
        return Err("backgroundColor must look like #1a2b3c".into());
    }
    let recommended = o.profile == ManifestProfile::Recommended;
    let agent = js_trim(
        o.agent_description
            .as_deref()
            .unwrap_or(DEFAULT_DESCRIPTION),
    );
    Ok(SlackAppManifest {
        _metadata: Metadata {
            major_version: 1,
            minor_version: 1,
        },
        display_information: Display {
            name,
            description,
            background_color: o.background_color.clone(),
        },
        features: Features {
            app_home: AppHome {
                home_tab_enabled: false,
                messages_tab_enabled: true,
                messages_tab_read_only_enabled: false,
            },
            bot_user: BotUser {
                display_name: bot_name,
                always_online: true,
            },
            agent_view: recommended.then(|| AgentView {
                agent_description: if agent.is_empty() {
                    DEFAULT_DESCRIPTION
                } else {
                    agent
                }
                .to_owned(),
            }),
        },
        oauth_config: OAuth {
            scopes: Scopes {
                bot: (if recommended { REC_SCOPES } else { MIN_SCOPES })
                    .iter()
                    .map(|v| (*v).to_owned())
                    .collect(),
            },
        },
        settings: Settings {
            event_subscriptions: Events {
                bot_events: (if recommended { REC_EVENTS } else { MIN_EVENTS })
                    .iter()
                    .map(|v| (*v).to_owned())
                    .collect(),
            },
            interactivity: Interactivity { is_enabled: true },
            org_deploy_enabled: false,
            socket_mode_enabled: true,
            token_rotation_enabled: false,
        },
    })
}
fn scalar(v: &str) -> String {
    serde_json::to_string(v).unwrap_or_default()
}
/// Renders YAML in the same field order as `renderSlackManifestYaml`.
pub fn render_slack_manifest_yaml(m: &SlackAppManifest) -> String {
    let mut out = format!(
        "_metadata:\n  major_version: 1\n  minor_version: 1\ndisplay_information:\n  name: {}\n",
        scalar(&m.display_information.name)
    );
    if let Some(v) = &m.display_information.description {
        out.push_str(&format!("  description: {}\n", scalar(v)));
    }
    if let Some(v) = &m.display_information.background_color {
        out.push_str(&format!("  background_color: {}\n", scalar(v)));
    }
    out.push_str(&format!("features:\n  app_home:\n    home_tab_enabled: false\n    messages_tab_enabled: true\n    messages_tab_read_only_enabled: false\n  bot_user:\n    display_name: {}\n    always_online: true\n", scalar(&m.features.bot_user.display_name)));
    if let Some(v) = &m.features.agent_view {
        out.push_str(&format!(
            "  agent_view:\n    agent_description: {}\n",
            scalar(&v.agent_description)
        ));
    }
    out.push_str("oauth_config:\n  scopes:\n    bot:\n");
    for v in &m.oauth_config.scopes.bot {
        out.push_str(&format!("      - {}\n", scalar(v)));
    }
    out.push_str("settings:\n  event_subscriptions:\n    bot_events:\n");
    for v in &m.settings.event_subscriptions.bot_events {
        out.push_str(&format!("      - {}\n", scalar(v)));
    }
    out.push_str("  interactivity:\n    is_enabled: true\n  org_deploy_enabled: false\n  socket_mode_enabled: true\n  token_rotation_enabled: false\n");
    out
}
/// Encodes the compact manifest as the `encodeSlackManifestDeepLink` URL.
pub fn encode_slack_manifest_deep_link(m: &SlackAppManifest) -> String {
    use std::fmt::Write;
    let json = serde_json::to_string(m).unwrap_or_default();
    let mut out = String::from("https://api.slack.com/apps?new_app=1&manifest_json=");
    for b in json.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
#[cfg(test)]
#[path = "manifest_tests.rs"]
mod tests;
