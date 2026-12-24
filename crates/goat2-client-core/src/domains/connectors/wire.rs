//! Reads `GET /api/connectors/snapshot`. Fields a host does not send, or sends in another shape, count as absent, so an
//! older or newer host still gets a list. Only a record without an ID is left out, and it is counted.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::ConnectAppsError;
use super::google::{self, Transfers};
use super::types::{
    ConnectAppAccount, ConnectAppApproval, ConnectAppCategory, ConnectAppStateReason,
};

pub(super) struct Snapshot {
    pub machine_id: String,
    pub phone_can_install_catalog: bool,
    pub catalog: Vec<CatalogEntry>,
    pub connectors: Vec<Connector>,
    pub channels: Vec<Channel>,
    pub recommended_ids: Vec<String>,
    /// Waiting installs by connector ID.
    pub install_approvals: BTreeMap<String, ConnectAppApproval>,
    /// Tool names each connector has shown.
    pub tools: BTreeMap<String, Vec<String>>,
    /// Tools to review before consent, by connector ID.
    pub review_tools: BTreeMap<String, Vec<String>>,
    /// Connector IDs whose own OAuth client ID is saved.
    pub own_client_ids: BTreeSet<String>,
    pub google: Transfers,
    pub skipped: usize,
}

pub(super) struct CatalogEntry {
    pub id: String,
    pub display_name: String,
    /// The channel this entry stands for.
    pub channel_platform: Option<String>,
    pub ready: bool,
    pub auth_mode: String,
    pub requires_app_registration: bool,
    /// GOAT's own approved OAuth client serves this app.
    pub managed_oauth_client: bool,
    /// Why nobody can connect this app yet.
    pub unavailable: Option<ConnectAppStateReason>,
    pub google: bool,
    pub transport: String,
    pub oauth_supported: bool,
    pub macos_only: bool,
    pub topic: Option<ConnectAppCategory>,
    pub featured: bool,
}

pub(super) struct Connector {
    pub id: String,
    pub display_name: String,
    pub preset_id: Option<String>,
    pub from_catalog: bool,
    pub enabled: bool,
    pub onboarding: String,
    pub health: String,
    pub surface_hash: Option<String>,
    pub consented: bool,
    pub url: Option<String>,
    /// `None` when the record has no usable spec.
    pub oauth_supported: Option<bool>,
    pub accounts: Vec<ConnectAppAccount>,
}

pub(super) struct Channel {
    pub platform: String,
    pub display_name: String,
    pub connected: bool,
}

type Object = Map<String, Value>;

pub(super) fn string(object: &Object, key: &str) -> Option<String> {
    text(object.get(key)?)
}

pub(super) fn is_true(object: &Object, key: &str) -> bool {
    object.get(key).and_then(Value::as_bool) == Some(true)
}

/// The records under `key` that `read` accepts. The first record of an ID wins.
fn records<T>(
    root: &Object,
    key: &'static str,
    skipped: &mut usize,
    id: fn(&T) -> &str,
    read: impl Fn(&Object) -> Option<T>,
) -> Result<Vec<T>, ConnectAppsError> {
    let list = match root.get(key) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => {
            return Err(ConnectAppsError::InvalidSnapshot(format!(
                "{key} is not a list"
            )));
        }
    };
    let mut out: Vec<T> = Vec::with_capacity(list.len());
    for value in list {
        match value.as_object().and_then(&read) {
            Some(record) if !out.iter().any(|seen| id(seen) == id(&record)) => out.push(record),
            _ => *skipped += 1,
        }
    }
    Ok(out)
}

fn topic(raw: &str) -> Option<ConnectAppCategory> {
    ConnectAppCategory::ALL
        .into_iter()
        .find(|category| category.code() == raw)
}

fn catalog_entry(object: &Object) -> Option<CatalogEntry> {
    let id = string(object, "id")?;
    let category = string(object, "category").unwrap_or_default();
    let channel_platform = string(object, "channelPlatform")
        .or_else(|| (category == "first_party_channel").then(|| id.clone()));
    Some(CatalogEntry {
        display_name: string(object, "displayName").unwrap_or_else(|| id.clone()),
        channel_platform,
        ready: string(object, "availability").is_none_or(|value| value == "ready"),
        auth_mode: string(object, "authMode").unwrap_or_default(),
        requires_app_registration: is_true(object, "requiresAppRegistration"),
        managed_oauth_client: is_true(object, "managedOauthClient"),
        unavailable: object
            .get("unavailableReason")
            .filter(|reason| !reason.is_null())
            .map(|reason| match reason.as_str() {
                Some("needs_provider_approval") => ConnectAppStateReason::NeedsProviderApproval,
                Some("not_released") => ConnectAppStateReason::NotReleased,
                _ => ConnectAppStateReason::Unknown,
            }),
        google: category == "google_workspace",
        transport: string(object, "transport").unwrap_or_default(),
        oauth_supported: is_true(object, "oauthSupported"),
        macos_only: is_true(object, "macosOnly"),
        topic: string(object, "topic").as_deref().and_then(topic),
        featured: is_true(object, "featured"),
        id,
    })
}

fn account(value: &Value) -> Option<ConnectAppAccount> {
    let object = value.as_object()?;
    let id = string(object, "id")?;
    Some(ConnectAppAccount {
        label: string(object, "label").filter(|label| *label != id),
        display_email: string(object, "displayEmail").or_else(|| string(object, "email")),
        is_default: is_true(object, "isDefault"),
        needs_sign_in: is_true(object, "needsSignIn"),
        id,
    })
}

fn connector(object: &Object) -> Option<Connector> {
    let id = string(object, "id")?;
    let spec = object.get("spec").and_then(Value::as_object);
    Some(Connector {
        display_name: string(object, "displayName").unwrap_or_else(|| id.clone()),
        preset_id: string(object, "catalogPresetId"),
        from_catalog: string(object, "origin").as_deref() == Some("catalog"),
        enabled: is_true(object, "enabled"),
        onboarding: string(object, "onboardingState").unwrap_or_default(),
        health: string(object, "health").unwrap_or_default(),
        surface_hash: string(object, "surfaceHash"),
        consented: string(object, "consentedSurfaceHash").is_some(),
        url: spec.and_then(|spec| string(spec, "url")),
        // The fields of a spec are snake_case on the wire.
        oauth_supported: spec
            .and_then(|spec| spec.get("oauth_supported"))
            .and_then(Value::as_bool),
        accounts: object
            .get("accounts")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(account).collect())
            .unwrap_or_default(),
        id,
    })
}

fn channel(object: &Object) -> Option<Channel> {
    let platform = string(object, "platform")?;
    Some(Channel {
        display_name: string(object, "displayName").unwrap_or_else(|| platform.clone()),
        connected: is_true(object, "connected"),
        platform,
    })
}

/// Waiting installs by connector ID. Of several for one connector, the one that expires last counts.
fn install_approvals(root: &Object) -> BTreeMap<String, ConnectAppApproval> {
    let mut out: BTreeMap<String, ConnectAppApproval> = BTreeMap::new();
    let list = root.get("pendingApprovals").and_then(Value::as_array);
    for object in list.into_iter().flatten().filter_map(Value::as_object) {
        if string(object, "kind").as_deref() != Some("install_preview") {
            continue;
        }
        let (Some(id), Some(approval_id), Some(approval_hash)) = (
            string(object, "connectorId"),
            string(object, "approvalId"),
            string(object, "approvalHash"),
        ) else {
            continue;
        };
        let approval = ConnectAppApproval {
            approval_id,
            approval_hash,
            expires_at_ms: object.get("expiresAtMs").and_then(Value::as_i64),
        };
        if out
            .get(&id)
            .is_none_or(|seen| seen.expires_at_ms < approval.expires_at_ms)
        {
            out.insert(id, approval);
        }
    }
    out
}

/// Lists by connector ID under `key`.
fn lists(
    root: &Object,
    key: &str,
    read: impl Fn(&Value) -> Option<String>,
) -> BTreeMap<String, Vec<String>> {
    let connectors = root.get(key).and_then(Value::as_object);
    connectors
        .into_iter()
        .flatten()
        .map(|(id, list)| {
            let names = list.as_array().into_iter().flatten().filter_map(&read);
            (id.clone(), names.collect())
        })
        .collect()
}

fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn texts(root: &Object, key: &str) -> impl Iterator<Item = String> {
    let list = root.get(key).and_then(Value::as_array);
    list.into_iter().flatten().filter_map(text)
}

/// GitHub is signed in to under Source Control, so it is no app to connect. Older hosts still list it.
fn is_source_control(platform: Option<&str>) -> bool {
    platform.is_some_and(|platform| platform.eq_ignore_ascii_case("github"))
}

/// `None` when there is no snapshot: empty text or `null`.
pub(super) fn parse(raw: &str) -> Result<Option<Snapshot>, ConnectAppsError> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        ConnectAppsError::InvalidSnapshot(super::json_position("snapshot", &error))
    })?;
    let root = match &value {
        Value::Null => return Ok(None),
        Value::Object(root) => root,
        _ => {
            return Err(ConnectAppsError::InvalidSnapshot(
                "snapshot is not an object".to_owned(),
            ));
        }
    };
    // An error body has no machine ID. Without this check it would read as a computer with no apps.
    let machine_id = string(root, "machineId")
        .ok_or_else(|| ConnectAppsError::InvalidSnapshot("snapshot has no machineId".to_owned()))?;
    let mut skipped = 0;
    let mut catalog = records(root, "catalog", &mut skipped, |e| &e.id, catalog_entry)?;
    catalog.retain(|entry| !is_source_control(entry.channel_platform.as_deref()));
    let mut channels = records(root, "channels", &mut skipped, |c| &c.platform, channel)?;
    channels.retain(|channel| !is_source_control(Some(&channel.platform)));
    Ok(Some(Snapshot {
        machine_id,
        phone_can_install_catalog: is_true(root, "phoneCanInstallCatalog"),
        catalog,
        connectors: records(root, "connectors", &mut skipped, |c| &c.id, connector)?,
        channels,
        recommended_ids: texts(root, "recommendedIds").collect(),
        install_approvals: install_approvals(root),
        tools: lists(root, "connectorTools", |tool| {
            string(tool.as_object()?, "toolName")
        }),
        review_tools: lists(root, "reviewTools", text),
        own_client_ids: texts(root, "ownClientIds").collect(),
        google: google::parse(root),
        skipped,
    }))
}
