//! Joins catalog, connectors and channels into one list, then counts, filters and groups it.

use std::collections::BTreeSet;

use super::actions::{AppFacts, channel_action, reconsent_hash};
use super::google::{self, Transfers};
use super::query::{ConnectAppLocalState, ConnectAppsQuery};
use super::state::{HostState, connector_state, with_local};
use super::taxonomy;
use super::types::{
    ConnectAppAction, ConnectAppCategory, ConnectAppItem, ConnectAppKind, ConnectAppSetupKind,
    ConnectAppState, ConnectAppStateReason, ConnectAppsCategoryCount, ConnectAppsEmptyReason,
    ConnectAppsMachine, ConnectAppsProjection, ConnectAppsSection, ConnectAppsSectionKind,
    ConnectAppsStatus, ConnectAppsView,
};
use super::wire::{CatalogEntry, Channel, Connector, Snapshot};

/// Most apps the recommended section takes from the catalog when the host recommends none.
const RECOMMENDED_FALLBACK_MAX: usize = 6;

pub(super) fn project(
    snapshot: Option<&Snapshot>,
    query: &ConnectAppsQuery,
) -> ConnectAppsProjection {
    let all = snapshot.map(|s| items(s, query)).unwrap_or_default();
    let is_connected = |item: &&ConnectAppItem| item.state == ConnectAppState::Connected;
    let connected_count = all.iter().filter(is_connected).count();
    let needs_reauth_count = all.iter().filter(|item| item.needs_reauth).count();

    let words = search_words(&query.search);
    let in_view: Vec<&ConnectAppItem> = all
        .iter()
        .filter(|item| query.view == ConnectAppsView::All || is_connected(item))
        .collect();
    let categories = category_counts(&in_view);
    let shown: Vec<ConnectAppItem> = in_view
        .iter()
        .filter(|item| {
            query
                .category
                .is_none_or(|category| item.category == category)
        })
        .filter(|item| matches(item, tools_of(snapshot, item), &words))
        .map(|item| (*item).clone())
        .collect();

    let status = match snapshot {
        _ if query.offline => ConnectAppsStatus::Offline,
        None => ConnectAppsStatus::NotLoaded,
        Some(_) if all.is_empty() => ConnectAppsStatus::Empty,
        Some(_) => ConnectAppsStatus::Ready,
    };
    let empty_reason = shown.is_empty().then(|| {
        if snapshot.is_none() && query.offline {
            ConnectAppsEmptyReason::Offline
        } else if snapshot.is_none() {
            ConnectAppsEmptyReason::NotLoaded
        } else if all.is_empty() {
            ConnectAppsEmptyReason::NoApps
        } else if in_view.is_empty() {
            ConnectAppsEmptyReason::NoConnectedApps
        } else {
            ConnectAppsEmptyReason::NoMatches
        }
    });
    let whole_list =
        query.view == ConnectAppsView::All && query.category.is_none() && words.is_empty();
    let sections = if whole_list {
        let recommended = snapshot.map_or(&[][..], |s| &s.recommended_ids);
        browse_sections(&shown, recommended, &categories)
    } else {
        section(
            ConnectAppsSectionKind::Results,
            query.category,
            keys(&shown),
        )
        .into_iter()
        .collect()
    };

    let unknown = Transfers::default();
    let google = snapshot.map_or(&unknown, |s| &s.google);
    ConnectAppsProjection {
        machine: snapshot
            .map(|s| ConnectAppsMachine {
                machine_id: Some(s.machine_id.clone()),
                phone_can_install_catalog: s.phone_can_install_catalog,
            })
            .unwrap_or_default(),
        status,
        empty_reason,
        view: query.view,
        category: query.category,
        search: query
            .search
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        connected_count,
        needs_reauth_count,
        show_reauth_dot: needs_reauth_count > 0,
        categories,
        sections,
        items: shown,
        google_ai_transfer: google.for_bot(query.bot_id.as_deref()).clone(),
        google_ai_transfer_per_bot: google.per_bot.clone(),
        google_ai_transfer_unlisted_bot: google.unlisted_bot.clone(),
        google_ai_transfer_per_provider: google.per_provider.clone(),
        google_ai_transfer_unlisted_provider: google.unlisted_provider.clone(),
        skipped_record_count: snapshot.map_or(0, |s| s.skipped),
    }
}

/// Whether a connector is this catalog app. A custom server can use the same ID without being the app.
fn is_preset(connector: &Connector, entry: &CatalogEntry) -> bool {
    match &connector.preset_id {
        Some(preset) => *preset == entry.id,
        None => connector.from_catalog && connector.id == entry.id,
    }
}

/// Catalog order first, then other connectors by name, then other channels in host order.
fn items(snapshot: &Snapshot, query: &ConnectAppsQuery) -> Vec<ConnectAppItem> {
    let mut out = Vec::new();
    for entry in &snapshot.catalog {
        if let Some(platform) = &entry.channel_platform {
            let channel = snapshot.channels.iter().find(|c| c.platform == *platform);
            out.push(channel_item(platform, channel, Some(entry), query));
            continue;
        }
        let installed: Vec<&Connector> = snapshot
            .connectors
            .iter()
            .filter(|connector| is_preset(connector, entry))
            .collect();
        for connector in &installed {
            out.push(app_item(snapshot, Some(entry), Some(connector), query));
        }
        // The ID may belong to a custom server. Installing over it would replace that server.
        let id_taken = snapshot.connectors.iter().any(|c| c.id == entry.id);
        if installed.is_empty() && !id_taken && entry.ready {
            out.push(app_item(snapshot, Some(entry), None, query));
        }
    }

    let mut others: Vec<&Connector> = snapshot
        .connectors
        .iter()
        .filter(|connector| {
            !snapshot
                .catalog
                .iter()
                .any(|entry| entry.channel_platform.is_none() && is_preset(connector, entry))
        })
        .collect();
    others.sort_by_cached_key(|c| (c.display_name.to_lowercase(), c.id.clone()));
    for connector in others {
        out.push(app_item(snapshot, None, Some(connector), query));
    }

    for channel in &snapshot.channels {
        let listed = snapshot
            .catalog
            .iter()
            .any(|entry| entry.channel_platform.as_deref() == Some(&channel.platform));
        if !listed {
            out.push(channel_item(&channel.platform, Some(channel), None, query));
        }
    }
    let mut seen = BTreeSet::new();
    out.retain(|item| seen.insert(item.key.clone()));
    out
}

/// An installed app nobody can sign in to. It must not ask for a sign-in, and it keeps what it still is.
fn closed(host: HostState, reason: Option<ConnectAppStateReason>) -> HostState {
    match host.state {
        ConnectAppState::NeedsReconsent => host,
        ConnectAppState::NeedsReauth => HostState::new(ConnectAppState::NotConnected, reason),
        _ if host.reason == Some(ConnectAppStateReason::SignInRequired) => {
            HostState::new(ConnectAppState::NotConnected, reason)
        }
        _ => HostState::new(host.state, host.reason),
    }
}

/// One app. At least one of `entry` and `connector` is present.
fn app_item(
    snapshot: &Snapshot,
    entry: Option<&CatalogEntry>,
    connector: Option<&Connector>,
    query: &ConnectAppsQuery,
) -> ConnectAppItem {
    let id = connector
        .map(|c| c.id.as_str())
        .or(entry.map(|e| e.id.as_str()))
        .unwrap_or_default();
    let key = format!("app:{id}");
    let approval = snapshot.install_approvals.get(id);
    let oauth = connector
        .and_then(|c| c.oauth_supported)
        .unwrap_or_else(|| entry.is_some_and(|e| e.oauth_supported));
    let unavailable = entry.and_then(|e| e.unavailable);
    let host = match connector {
        Some(connector) => {
            let host = connector_state(connector, oauth);
            if unavailable.is_some() {
                closed(host, unavailable)
            } else {
                host
            }
        }
        None if approval.is_some() => HostState::new(ConnectAppState::PendingApproval, None),
        None => HostState::new(
            ConnectAppState::NotConnected,
            unavailable.or(Some(ConnectAppStateReason::NotInstalled)),
        ),
    };
    // Nothing can be running for an app that is closed.
    let local = query
        .local_states
        .get(&key)
        .copied()
        .filter(|_| unavailable.is_none());
    let facts = AppFacts {
        entry,
        connector,
        host,
        oauth,
        phone_can_install: snapshot.phone_can_install_catalog,
        client_configured: query.client_configured_keys.contains(&key)
            || snapshot.own_client_ids.contains(id),
        has_approval: approval.is_some(),
        local,
    };
    let (state, state_reason) = with_local(host, local);
    let allowed_actions = if query.offline {
        Vec::new()
    } else {
        facts.actions()
    };
    let known = entry.and_then(|e| taxonomy::known(&e.id));
    let consent = host.state == ConnectAppState::NeedsReconsent;
    let is_google = google::is_google_workspace(entry, connector);
    let transfer = if is_google {
        snapshot.google.for_bot(query.bot_id.as_deref()).clone()
    } else {
        google::not_google()
    };
    ConnectAppItem {
        id: id.to_owned(),
        kind: if entry.is_some() {
            ConnectAppKind::CatalogApp
        } else {
            ConnectAppKind::CustomApp
        },
        display_name: connector
            .map(|c| c.display_name.clone())
            .or_else(|| entry.map(|e| e.display_name.clone()))
            .unwrap_or_default(),
        preset_id: entry.map(|e| e.id.clone()),
        channel_platform: None,
        category: category(entry, known.map(|(topic, _)| topic)),
        capabilities: known.map(|(_, list)| list.to_vec()).unwrap_or_default(),
        featured: entry.is_some_and(|e| e.featured),
        macos_only: entry.is_some_and(|e| e.macos_only),
        managed_oauth_client: entry.is_some_and(|e| e.managed_oauth_client),
        installed: connector.is_some(),
        enabled: connector.is_some_and(|c| c.enabled),
        state,
        state_reason,
        needs_reauth: host.needs_reauth,
        client_change: allowed_actions
            .contains(&ConnectAppAction::ChangeClient)
            .then(|| facts.client(ConnectAppSetupKind::ChangeClient)),
        allowed_actions,
        setup: facts.setup(),
        requires_google_ai_transfer_consent: is_google,
        google_ai_transfer_policy: transfer.policy,
        google_ai_transfer_fingerprint: transfer.fingerprint,
        google_ai_transfer_provider_instance_id: transfer.provider_instance_id,
        google_ai_transfer_reason: transfer.reason,
        can_attest_paid_gemini_key: transfer.can_attest_paid_gemini_key,
        paid_gemini_key_attested: transfer.paid_gemini_key_attested,
        accounts: connector.map(|c| c.accounts.clone()).unwrap_or_default(),
        approval: approval
            .filter(|_| host.state == ConnectAppState::PendingApproval)
            .cloned(),
        reconsent_surface_hash: connector
            .filter(|_| consent)
            .and_then(reconsent_hash)
            .map(str::to_owned),
        review_tools: snapshot
            .review_tools
            .get(id)
            .filter(|_| consent)
            .cloned()
            .unwrap_or_default(),
        key,
    }
}

fn channel_item(
    platform: &str,
    channel: Option<&Channel>,
    entry: Option<&CatalogEntry>,
    query: &ConnectAppsQuery,
) -> ConnectAppItem {
    let key = format!("channel:{platform}");
    let connected = channel.is_some_and(|c| c.connected);
    let host = if connected {
        HostState::new(ConnectAppState::Connected, None)
    } else {
        HostState::new(
            ConnectAppState::NotConnected,
            Some(ConnectAppStateReason::ChannelNotConnected),
        )
    };
    let local: Option<ConnectAppLocalState> = query.local_states.get(&key).copied();
    let (state, state_reason) = with_local(host, local);
    let known = taxonomy::known(platform);
    let transfer = google::not_google();
    ConnectAppItem {
        id: platform.to_owned(),
        kind: ConnectAppKind::Channel,
        display_name: channel
            .map(|c| c.display_name.clone())
            .or_else(|| entry.map(|e| e.display_name.clone()))
            .unwrap_or_else(|| platform.to_owned()),
        preset_id: entry.map(|e| e.id.clone()),
        channel_platform: Some(platform.to_owned()),
        category: category(entry, known.map(|(topic, _)| topic)),
        capabilities: known.map(|(_, list)| list.to_vec()).unwrap_or_default(),
        featured: entry.is_some_and(|e| e.featured),
        macos_only: entry.is_some_and(|e| e.macos_only),
        managed_oauth_client: entry.is_some_and(|e| e.managed_oauth_client),
        installed: connected,
        enabled: connected,
        state,
        state_reason,
        needs_reauth: false,
        allowed_actions: if query.offline {
            Vec::new()
        } else {
            vec![channel_action(platform)]
        },
        setup: None,
        client_change: None,
        requires_google_ai_transfer_consent: false,
        google_ai_transfer_policy: transfer.policy,
        google_ai_transfer_fingerprint: transfer.fingerprint,
        google_ai_transfer_provider_instance_id: transfer.provider_instance_id,
        google_ai_transfer_reason: transfer.reason,
        can_attest_paid_gemini_key: transfer.can_attest_paid_gemini_key,
        paid_gemini_key_attested: transfer.paid_gemini_key_attested,
        accounts: Vec::new(),
        approval: None,
        reconsent_surface_hash: None,
        review_tools: Vec::new(),
        key,
    }
}

fn category(entry: Option<&CatalogEntry>, known: Option<ConnectAppCategory>) -> ConnectAppCategory {
    entry
        .and_then(|e| e.topic)
        .or(known)
        .unwrap_or(ConnectAppCategory::Other)
}

fn category_counts(items: &[&ConnectAppItem]) -> Vec<ConnectAppsCategoryCount> {
    ConnectAppCategory::ALL
        .into_iter()
        .map(|category| ConnectAppsCategoryCount {
            category,
            count: items.iter().filter(|i| i.category == category).count(),
        })
        .filter(|entry| entry.count > 0)
        .collect()
}

/// Lower case, with the separators of IDs and codes read as spaces.
fn fold(text: &str) -> String {
    text.to_lowercase().replace(['-', '_'], " ")
}

fn search_words(search: &str) -> Vec<String> {
    fold(search).split_whitespace().map(str::to_owned).collect()
}

fn tools_of<'a>(snapshot: Option<&'a Snapshot>, item: &ConnectAppItem) -> &'a [String] {
    if item.kind == ConnectAppKind::Channel {
        return &[];
    }
    snapshot
        .and_then(|s| s.tools.get(&item.id))
        .map_or(&[], Vec::as_slice)
}

/// Every word has to appear in the name, ID, topic, a capability or a tool of the app.
fn matches(item: &ConnectAppItem, tools: &[String], words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let fields: Vec<String> = [&item.display_name, &item.id]
        .into_iter()
        .map(String::as_str)
        .chain(item.preset_id.as_deref())
        .chain([item.category.code()])
        .chain(item.capabilities.iter().copied())
        .chain(tools.iter().map(String::as_str))
        .map(fold)
        .collect();
    words
        .iter()
        .all(|word| fields.iter().any(|field| field.contains(word)))
}

fn keys(items: &[ConnectAppItem]) -> Vec<String> {
    items.iter().map(|item| item.key.clone()).collect()
}

/// `None` for a section without apps, so a screen never shows an empty heading.
fn section(
    kind: ConnectAppsSectionKind,
    category: Option<ConnectAppCategory>,
    item_keys: Vec<String>,
) -> Option<ConnectAppsSection> {
    (!item_keys.is_empty()).then_some(ConnectAppsSection {
        kind,
        category,
        item_keys,
    })
}

/// Not there yet, and open to everyone.
fn can_be_added(item: &ConnectAppItem) -> bool {
    !item.installed
        && !matches!(
            item.state_reason,
            Some(
                ConnectAppStateReason::NeedsProviderApproval
                    | ConnectAppStateReason::NotReleased
                    | ConnectAppStateReason::Unknown
            )
        )
}

fn recommended_keys(items: &[ConnectAppItem], recommended_ids: &[String]) -> Vec<String> {
    let mut picked: Vec<String> = Vec::new();
    for id in recommended_ids {
        let found = items
            .iter()
            .find(|i| can_be_added(i) && i.preset_id.as_ref() == Some(id));
        if let Some(item) = found.filter(|item| !picked.contains(&item.key)) {
            picked.push(item.key.clone());
        }
    }
    if !picked.is_empty() {
        return picked;
    }
    let open = || {
        items
            .iter()
            .filter(|i| can_be_added(i) && i.preset_id.is_some())
    };
    let any_featured = open().any(|item| item.featured);
    open()
        .filter(|item| item.featured || !any_featured)
        .take(RECOMMENDED_FALLBACK_MAX)
        .map(|item| item.key.clone())
        .collect()
}

fn browse_sections(
    items: &[ConnectAppItem],
    recommended_ids: &[String],
    categories: &[ConnectAppsCategoryCount],
) -> Vec<ConnectAppsSection> {
    let pick = |wanted: &dyn Fn(&ConnectAppItem) -> bool| -> Vec<String> {
        items
            .iter()
            .filter(|item| wanted(item))
            .map(|item| item.key.clone())
            .collect()
    };
    let mut out: Vec<Option<ConnectAppsSection>> = vec![
        section(
            ConnectAppsSectionKind::Recommended,
            None,
            recommended_keys(items, recommended_ids),
        ),
        section(
            ConnectAppsSectionKind::Featured,
            None,
            pick(&|item| item.featured),
        ),
    ];
    for entry in categories {
        out.push(section(
            ConnectAppsSectionKind::Category,
            Some(entry.category),
            pick(&|item| item.category == entry.category),
        ));
    }
    out.into_iter().flatten().collect()
}
