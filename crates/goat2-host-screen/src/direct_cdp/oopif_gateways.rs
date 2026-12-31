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

/// What the page shows of an <iframe> (this): the address the page gave it, whether a person can see it, where it is on
/// the page, and whether the page or that address names a gift, loyalty or voucher card. A frame is not seen when it is
/// hidden, tiny, cut away, or where nobody can scroll to. Same-origin frames around it are followed outwards.
const FRAME_SHOWN_FN: &str = r#"function () {
  var kind = "(?:e?gift[-_]?card|(?:loyalty|rewards?)[-_]?card|gift[-_]?certificate|voucher)";
  var name = new RegExp("(?:^|[-_])" + kind + "(?:[-_]*(?:form|fields?|container|wrapper|panel|section|number|input|box|code|redeem))*$", "i");
  var address = new URL(this.src, this.baseURI);
  var answer = { src: address.href, shown: false, gift: new RegExp("[?&#](?:type|brand|component|variant)=" + kind, "i").test(address.search + address.hash) };
  function marked(el) {
    var names = [el.getAttribute("id") || "", el.getAttribute("name") || ""].concat((el.getAttribute("class") || "").split(/\s+/));
    var text = [el.getAttribute("title"), el.getAttribute("aria-label")].join(" ");
    return names.some(function (each) { return name.test(each.replace(/([a-z])([A-Z])/g, "$1-$2")); }) ||
      (/gift|loyalty|voucher/i.test(text) && !/credit|debit|bank|payment/i.test(text));
  }
  function outside(el) {
    var root = el.getRootNode();
    return el.assignedSlot || el.parentElement || (root && root.host) || null;
  }
  // The part of [from, to] that a box leaves to see. What a scroll box can scroll back is where the box is.
  function cut(from, to, start, end, overflow, scrolled, least, most) {
    if (overflow === "visible") return [from, to];
    if (!/auto|scroll/.test(overflow)) return [Math.max(from, start), Math.min(to, end)];
    return to - start + scrolled > least && from - start + scrolled < most ? [start, end] : [0, 0];
  }
  var x = 0, y = 0;
  for (var at = this, hops = 0; hops < 8; hops += 1) {
    var win = at.isConnected && at.ownerDocument.defaultView;
    if (!win || !at.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return answer;
    var r = at.getBoundingClientRect(), across = [r.left, r.right], down = [r.top, r.bottom];
    if (r.width < 10 || r.height < 10) return answer;
    var position = win.getComputedStyle(at).position, level = 0;
    for (var up = at; up && up !== at.ownerDocument.body; up = outside(up), level += 1) {
      if (level < 6 && marked(up)) answer.gift = true;
      if (level === 0) continue;
      var style = win.getComputedStyle(up), b = up.getBoundingClientRect();
      // A fixed or absolute box is cut only by the boxes that hold it.
      var holds = style.transform !== "none" || (position === "fixed" ? false : position !== "absolute" || style.position !== "static");
      if (!holds || style.display === "contents") continue;
      position = style.position;
      var left = style.direction === "rtl" ? up.clientWidth - up.scrollWidth : 0;
      across = cut(across[0], across[1], b.left, b.right, style.overflowX, up.scrollLeft, left, left + up.scrollWidth);
      down = cut(down[0], down[1], b.top, b.bottom, style.overflowY, up.scrollTop, 0, up.scrollHeight);
    }
    var page = at.ownerDocument.scrollingElement || at.ownerDocument.documentElement;
    var fixed = position === "fixed", dx = fixed ? 0 : win.scrollX, dy = fixed ? 0 : win.scrollY;
    across = [Math.max(across[0] + dx, 0), Math.min(across[1] + dx, fixed ? win.innerWidth : page.scrollWidth)];
    down = [Math.max(down[0] + dy, 0), Math.min(down[1] + dy, fixed ? win.innerHeight : page.scrollHeight)];
    if (across[1] - across[0] < 10 || down[1] - down[0] < 10) return answer;
    x += r.left + win.scrollX; y += r.top + win.scrollY;
    at = win.frameElement;
    if (!at) return Object.assign(answer, { shown: true, x: x, y: y });
  }
  return answer;
}"#;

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
