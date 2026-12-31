//! The payment gateway frames a card fill may use. They stay closed to every other op.

use super::*;
use std::sync::LazyLock;

static CARD_GATEWAYS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let listed =
        include_str!("../../../../packages/browser-core/src/page-scripts/card_gateways.json");
    let mut hosts: Vec<String> = serde_json::from_str(listed).unwrap_or_default();
    if cfg!(test) {
        // Tests cannot serve pages for the real hosts.
        hosts.push("pay.gateway.localhost".to_owned());
    }
    hosts
});

/// Whether url is on a listed payment gateway, over https and on its usual port. A host the person blocked is not.
pub(super) fn is_card_gateway(url: &str, blocked_hosts: &[String]) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or_default();
    let listed = |entry: &String| {
        let rest = host.strip_suffix(entry.as_str());
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    parsed.scheme() == "https"
        && parsed.port().is_none()
        && CARD_GATEWAYS.iter().any(listed)
        && !goat2_contracts::blocked_browser_hosts::url_is_blocked(url, blocked_hosts)
}

/// What the page shows of an <iframe> (this), shared with Desktop.
const FRAME_SHOWN_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/card_frame.js");

/// One payment gateway frame a card fill may use.
pub(crate) struct CardGateway {
    pub(crate) on: TabHandle,
    pub(crate) origin: String,
    /// How many documents are around it.
    pub(crate) depth: usize,
}

#[derive(Default)]
pub(crate) struct CardGateways {
    /// The frames a person can see, from top to bottom.
    pub(crate) shown: Vec<CardGateway>,
    /// A gateway frame was left out: a document around it is not of the card's own https origin, or the page did not
    /// put the gateway there itself.
    pub(crate) left_out: bool,
    /// A gateway frame is hidden or takes another kind of card.
    pub(crate) unused: bool,
    /// A gateway frame is loading or did not say what it is, so nothing is known about the others either.
    pub(crate) silent: bool,
}

/// The payment gateway frames of the page.
pub(crate) async fn card_gateways(handle: &TabHandle, card_origin: &str) -> CardGateways {
    let mut found = CardGateways::default();
    let Some(map) = FrameMap::read(handle).await else {
        found.silent = true;
        return found;
    };
    let blocked_hosts = (handle.browser.policy)().blocked_hosts;
    let listed = |url: &str| is_card_gateway(url, &blocked_hosts);
    // Frames that did not answer for their tree are known by the last address the browser reported.
    let attached = handle
        .with_tab(|t| t.frame_sessions.clone())
        .unwrap_or_default();
    let quiet: Vec<String> = {
        let state = handle
            .browser
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let missing = attached
            .into_keys()
            .filter(|id| !map.nodes.contains_key(id));
        missing
            .filter(|id| state.frames.url.get(id).is_some_and(|url| listed(url)))
            .collect()
    };
    for id in quiet {
        let place = measure(handle, &id, FRAME_SHOWN_FN).await;
        found.silent |= place.is_none_or(|place| place["shown"] == true);
    }
    let own = |id: &String| map.nodes.get(id).is_some_and(|n| n.origin == card_origin);
    let mut placed = Vec::new();
    for (id, node) in &map.nodes {
        let loading = inherits_parent(&node.url);
        if *id == map.main || !(loading || (listed(&node.url) && listed(&node.origin))) {
            continue;
        }
        let around: Vec<_> = std::iter::successors(node.parent.as_ref(), |id| {
            map.nodes.get(*id)?.parent.as_ref()
        })
        .take(MAX_FRAME_DEPTH + 1)
        .collect();
        if !card_origin.starts_with("https://")
            || around.last() != Some(&&map.main)
            || !around.iter().all(|id| own(id))
        {
            found.left_out |= !loading;
            continue;
        }
        let Some(place) = measure(handle, id, FRAME_SHOWN_FN).await else {
            found.silent |= !loading;
            continue;
        };
        let ours = place["src"].as_str().is_some_and(listed);
        if loading {
            found.silent |= ours && place["shown"] == true;
            continue;
        }
        if place["shown"] != true || place["gift"] == true {
            found.unused = true;
            continue;
        }
        if !ours {
            found.left_out = true;
            continue;
        }
        let Some(session_id) = map.sessions.get(id).filter(|_| placed.len() < MAX_FRAMES) else {
            found.silent = true;
            continue;
        };
        let at = |key: &str| place[key].as_f64().unwrap_or_default();
        let gateway = CardGateway {
            on: handle.scoped(FrameScope {
                frame_id: id.clone(),
                session_id: session_id.clone(),
                loader_id: node.loader.clone(),
                card_gateway: true,
            }),
            origin: node.origin.clone(),
            depth: around.len(),
        };
        placed.push(((at("y"), at("x")), gateway));
    }
    placed.sort_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    found.shown = placed.into_iter().map(|(_, gateway)| gateway).collect();
    found
}
