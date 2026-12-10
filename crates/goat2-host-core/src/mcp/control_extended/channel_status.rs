//! `channel.list` and `channel.status` host handlers.

use super::*;

// ------------------------------------------------------------------ 6. channel.*

pub(super) fn build_channels(host: &Host) -> Vec<Value> {
    let settings = host.settings_store().get();

    // 1. bot_alerts
    let alerts_mode = settings.goat_bot_alerts;
    let muted = matches!(alerts_mode, GoatBotAlerts::Off);
    let cards = host.store().cards();
    let unread_threads = cards.iter().filter(|c| c.unread).count();
    let needs_you_threads = cards.iter().filter(|c| c.needs_you.is_some()).count();
    let open_inbox_items = host
        .inner
        .bot
        .inbox_feed()
        .watch()
        .and_then(|rx| rx.borrow().as_ref().ok().map(|list| list.items.len()))
        .unwrap_or(0);
    let latest_alert_seq = *host.bot_state().state().alerts_seq.borrow();
    let bot_alerts = json!({
        "channelId": "bot_alerts",
        "kind": "bot_alerts",
        "name": "Bot Alerts",
        "configured": true,
        "connected": true,
        "status": if muted { "muted" } else { "active" },
        "details": {
            "mode": alerts_mode,
            "unreadThreads": unread_threads,
            "needsYouThreads": needs_you_threads,
            "openInboxItems": open_inbox_items,
            "latestAlertSeq": latest_alert_seq,
        },
    });

    // 2. mesh
    let pen_links = host.mesh_state().pen_links_expect();
    let identity_alerts = host.mesh_state().identity_alerts().list().len();
    let (mesh_configured, mesh_connected, mesh_status, bound_members, connected_members) =
        match pen_links {
            Some(links) => {
                let bound = links.bound_members().len();
                let online = links
                    .fleet_machines()
                    .into_iter()
                    .filter(|m| m.status.state == MachineState::Online)
                    .count();
                let status = if identity_alerts > 0 {
                    "degraded"
                } else if online > 0 {
                    "connected"
                } else {
                    "idle"
                };
                (true, online > 0, status, bound, online)
            }
            None => {
                let status = if identity_alerts > 0 {
                    "degraded"
                } else {
                    "unconfigured"
                };
                (false, false, status, 0, 0)
            }
        };
    let mesh = json!({
        "channelId": "mesh",
        "kind": "mesh",
        "name": "Pen Mesh",
        "configured": mesh_configured,
        "connected": mesh_connected,
        "status": mesh_status,
        "details": {
            "boundMembers": bound_members,
            "connectedMembers": connected_members,
            "openIdentityAlerts": identity_alerts,
        },
    });

    // 3. phone (strictly counts/safe metadata — never noise_pub, invite codes, or PSKs)
    let (
        phone_configured,
        phone_connected,
        phone_status,
        paired_count,
        connected_phones,
        pending_pairings,
    ) = match host.mesh_state().phones().get() {
        Some(phones) => {
            let rows = phones.rows();
            let paired = rows.len();
            let connected = rows.iter().filter(|r| r.connected).count();
            let pending = phones.waiting().len();
            let configured = paired > 0 || pending > 0;
            let status = if connected > 0 {
                "connected"
            } else if configured {
                "idle"
            } else {
                "unconfigured"
            };
            (
                configured,
                connected > 0,
                status,
                paired,
                connected,
                pending,
            )
        }
        None => (false, false, "unconfigured", 0, 0, 0),
    };
    let phone = json!({
        "channelId": "phone",
        "kind": "phone",
        "name": "Paired Phones",
        "configured": phone_configured,
        "connected": phone_connected,
        "status": phone_status,
        "details": {
            "pairedCount": paired_count,
            "connectedCount": connected_phones,
            "pendingPairingCount": pending_pairings,
        },
    });

    // 4. browser_relay (never exposes relay credential)
    let relay_serves = host.screen_state().screen_relay().serves();
    let relay_attached = host.screen_state().screen_relay().is_attached();
    let headless_ready = host.screen_state().tab_port().helper_ready();
    let browser_relay = json!({
        "channelId": "browser_relay",
        "kind": "browser_relay",
        "name": "Browser Tab Relay",
        "configured": relay_serves || headless_ready,
        "connected": (relay_serves && relay_attached) || headless_ready,
        "status": if relay_serves && relay_attached {
            "connected"
        } else if headless_ready {
            "headless_fallback"
        } else if !relay_serves {
            "disabled"
        } else {
            "idle"
        },
        "details": {
            "serves": relay_serves,
            "attached": relay_attached,
            "headlessFallbackReady": headless_ready,
        },
    });

    // 5. forge
    let forge_serves = host.forge().serves_forge();
    let active_surfaces = host.forge().active_surface_count();
    let forge = json!({
        "channelId": "forge",
        "kind": "forge",
        "name": "Git Forge",
        "configured": true,
        "connected": forge_serves,
        "status": if forge_serves { "active" } else { "idle" },
        "details": {
            "serves": forge_serves,
            "activeSurfaces": active_surfaces,
        },
    });

    vec![bot_alerts, mesh, phone, browser_relay, forge]
}

pub(super) fn handle_channel_list(host: &Host, args: Value) -> SurfaceResult {
    let args: ChannelListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if let Some(ref kind) = args.kind
        && !is_valid_channel_kind(kind)
    {
        return invalid_params(
            "kind must be one of 'all', 'bot_alerts', 'mesh', 'phone', 'browser_relay', or 'forge'",
        );
    }

    let channels: Vec<Value> = build_channels(host)
        .into_iter()
        .filter(|ch| match args.kind.as_deref() {
            None | Some("all") => true,
            Some(kind) => ch["kind"].as_str() == Some(kind),
        })
        .collect();

    let mut out = json!({
        "channels": channels,
        "total": channels.len(),
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

pub(super) fn handle_channel_status(host: &Host, args: Value) -> SurfaceResult {
    let args: ChannelStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let channels = build_channels(host);

    if let Some(raw_id) = args.channel_id {
        let id = raw_id.trim();
        if id.is_empty() {
            return invalid_params("channelId must not be blank");
        }
        let Some(channel) = channels
            .into_iter()
            .find(|ch| ch["channelId"].as_str() == Some(id))
        else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "channel_not_found",
                format!(
                    "Channel '{}' was not found.",
                    crate::secrets::redact::redact_text(id)
                ),
                false,
            );
        };
        let mut out = json!({ "channel": channel });
        crate::control::redact_host_value(host, &mut out);
        return SurfaceResult::ok(out);
    }

    let connected_count = channels
        .iter()
        .filter(|ch| ch["connected"].as_bool() == Some(true))
        .count();
    let degraded_count = channels
        .iter()
        .filter(|ch| ch["status"].as_str() == Some("degraded"))
        .count();

    let mut out = json!({
        "channels": channels,
        "total": channels.len(),
        "connectedCount": connected_count,
        "degradedCount": degraded_count,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
