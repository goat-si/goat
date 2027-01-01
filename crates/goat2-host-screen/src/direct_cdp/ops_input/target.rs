use super::super::outcome::refused;
use super::super::scripts;
use super::super::tab::{OpError, TabHandle};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

/// A parsed request target (conditions.ts parseTarget).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Ref(u64),
    Selector(String),
    Point(f64, f64),
    ScreenshotPoint(f64, f64),
}

/// What must still say the same after a wait for a moving target.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Pinned {
    /// Nothing: a CSS selector names no words.
    Nothing,
    /// The control itself, which a role selector names.
    Name,
    /// The whole page, for which a ref was given out.
    Page,
}

impl Target {
    pub(crate) fn pinned(&self) -> Pinned {
        match self {
            Self::Ref(_) => Pinned::Page,
            Self::Selector(selector)
                if parse_role_selector_spec(split_nth(selector).0).is_some() =>
            {
                Pinned::Name
            }
            _ => Pinned::Nothing,
        }
    }
}

/// Whether a point is a pixel of the last screenshot rather than a CSS viewport point.
pub(super) fn is_screenshot_point(p: &Value) -> bool {
    let named = |key: &str| {
        p.get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    };
    p.get("coordinateSpace").and_then(Value::as_str) == Some("screenshot")
        || (named("observationId") && named("regionId"))
}

pub(crate) fn parse_target(raw: Option<&Value>) -> Option<Target> {
    let raw = raw?.as_object()?;
    match raw.get("kind")?.as_str()? {
        "ref" => {
            let id = raw.get("elementRef")?.get("backendNodeId")?.as_u64()?;
            (id > 0).then_some(Target::Ref(id))
        }
        "selector" => {
            let s = raw.get("selector")?.as_str()?;
            (!s.is_empty() && s.len() <= 2048).then(|| Target::Selector(s.to_owned()))
        }
        "point" => {
            let p = raw.get("point")?;
            let is_screenshot = is_screenshot_point(p);
            let (x, y) = (p.get("x")?.as_f64()?, p.get("y")?.as_f64()?);
            if !(x.is_finite() && y.is_finite()) {
                return None;
            }
            Some(if is_screenshot {
                Target::ScreenshotPoint(x, y)
            } else {
                Target::Point(x, y)
            })
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RoleNameMatcher {
    Substring(String),
    Exact(String),
    Regex { source: String, flags: String },
}

fn norm_role_text(s: &str) -> String {
    let nfc: String = s.nfc().collect();
    nfc.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn parse_role_selector_spec(
    selector: &str,
) -> Option<(String, Option<RoleNameMatcher>)> {
    let rest = selector.trim().strip_prefix("role=")?;
    let (role, tail) = match rest.find('[') {
        Some(i) => (&rest[..i], Some(&rest[i..])),
        None => (rest, None),
    };
    if role.is_empty()
        || !role
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let role = role.to_ascii_lowercase();
    let Some(tail) = tail else {
        return Some((role, None));
    };
    let inner = tail.strip_prefix("[name=")?.strip_suffix(']')?.trim();
    if let Some(after_slash) = inner.strip_prefix('/') {
        let last_slash = after_slash.rfind('/')?;
        let source = &after_slash[..last_slash];
        let flags = &after_slash[last_slash + 1..];
        if source.is_empty()
            || source.len() > 256
            || !flags.chars().all(|c| matches!(c, 'i' | 'm' | 's' | 'u'))
        {
            return None;
        }
        return Some((
            role,
            Some(RoleNameMatcher::Regex {
                source: source.to_owned(),
                flags: flags.to_owned(),
            }),
        ));
    }
    let (quoted, exact) = if let Some(s) = inner.strip_suffix(" s") {
        (s.trim_end(), true)
    } else if let Some(s) = inner.strip_suffix(" exact") {
        (s.trim_end(), true)
    } else if let Some(s) = inner.strip_suffix(" i") {
        (s.trim_end(), false)
    } else {
        (inner, false)
    };
    let name: String = serde_json::from_str(quoted).ok()?;
    let matcher = if exact {
        RoleNameMatcher::Exact(name)
    } else {
        RoleNameMatcher::Substring(name)
    };
    Some((role, Some(matcher)))
}

/// `role=button[name="Go"]` (compatibility helper returning string name when non-regex).
#[cfg(test)]
pub(crate) fn parse_role_selector(selector: &str) -> Option<(String, Option<String>)> {
    let (role, matcher) = parse_role_selector_spec(selector)?;
    let name = match matcher {
        None => None,
        Some(RoleNameMatcher::Substring(s) | RoleNameMatcher::Exact(s)) => Some(s),
        Some(RoleNameMatcher::Regex { .. }) => return None,
    };
    Some((role, name))
}

pub(crate) fn compile_role_regex(source: &str, flags: &str) -> Option<regex::Regex> {
    regex::RegexBuilder::new(source)
        .case_insensitive(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .dot_matches_new_line(flags.contains('s'))
        .size_limit(1 << 18)
        .build()
        .ok()
}

pub(crate) fn matches_role_name(
    matcher: &RoleNameMatcher,
    compiled: Option<&regex::Regex>,
    candidate: &str,
) -> bool {
    let got = norm_role_text(candidate);
    match matcher {
        RoleNameMatcher::Exact(wanted) => got == norm_role_text(wanted),
        RoleNameMatcher::Substring(wanted) => got
            .to_lowercase()
            .contains(&norm_role_text(wanted).to_lowercase()),
        RoleNameMatcher::Regex { .. } => compiled.is_some_and(|re| re.is_match(&got)),
    }
}

/// The addresses of the same-origin frames an element is in, innermost first and without the page itself; null
/// when the element is gone.
pub(crate) const FRAMES_OF_ELEMENT_FN: &str = "(function(id) { var reg = globalThis.__goat2_isolated_reg__; var ref = reg && reg.idToEl instanceof Map ? reg.idToEl.get(id) : null; var el = ref && typeof WeakRef === 'function' && ref instanceof WeakRef ? ref.deref() : ref; var win = el && el.isConnected && el.ownerDocument ? el.ownerDocument.defaultView : null; var out = []; for (var d = 0; win && d < 16; d += 1) { if (win === window) return out; out.push(String(win.location.href)); var host = win.frameElement; win = host ? host.ownerDocument.defaultView : null; } return null; })";

/// Whether an element a selector found is in no frame an observation withholds (redact_observe.rs): a selector
/// reaches into same-origin frames, and must not reach further than what the agent may see.
async fn in_open_frames(handle: &TabHandle, id: u64) -> bool {
    match handle.call_world(FRAMES_OF_ELEMENT_FN, &[json!(id)]).await {
        Ok(Value::Array(frames)) => !frames
            .iter()
            .filter_map(Value::as_str)
            .any(super::super::redact::is_sensitive_subframe_url),
        _ => false,
    }
}

/// A selector without its `>> nth=N`, and N.
fn split_nth(selector: &str) -> (&str, Option<i64>) {
    selector
        .rsplit_once(">>")
        .and_then(|(all, tail)| {
            let nth = tail.trim().strip_prefix("nth=")?.parse().ok()?;
            Some((all.trim_end(), Some(nth)))
        })
        .unwrap_or((selector, None))
}

/// The element a CSS selector finds, when an observation may show it.
async fn query(handle: &TabHandle, selector: &str) -> Result<Option<u64>, Value> {
    match handle
        .call_world(scripts::QUERY_SELECTOR_FN, &[json!(selector)])
        .await
    {
        Ok(found) => match found.as_u64() {
            Some(id) if in_open_frames(handle, id).await => Ok(Some(id)),
            _ => Ok(None),
        },
        // The document is changing, for example. A failed look for a second match must not pass for none.
        Err(OpError::Failed) => Err(refused("field_mismatch")),
        Err(OpError::Expired) => Err(refused("expired")),
        Err(OpError::Closed) => Err(refused("tab_closed")),
    }
}

/// The observe-walker id of a ref, role selector or CSS selector target. A selector that fits several elements is
/// refused unless `>> nth=N` names one.
pub(crate) async fn resolve_node(handle: &TabHandle, target: &Target) -> Result<u64, Value> {
    match target {
        Target::Ref(id) => Ok(*id),
        Target::Selector(selector) => {
            let (all, nth) = split_nth(selector);
            if let Some((role, matcher)) = parse_role_selector_spec(all) {
                if nth.is_some_and(|nth| nth != 0) {
                    return Err(refused("params_not_allowed"));
                }
                let compiled = match &matcher {
                    Some(RoleNameMatcher::Regex { source, flags }) => Some(
                        compile_role_regex(source, flags)
                            .ok_or_else(|| refused("params_not_allowed"))?,
                    ),
                    _ => None,
                };
                let limits = super::super::redact::lower_limits(None);
                let (observation, _) = super::super::ops::observe_value(handle, &limits, None)
                    .await
                    .map_err(|_| refused("field_mismatch"))?;
                let mut fitting = observation["elements"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|e| {
                        e["role"].as_str().map(str::to_ascii_lowercase).as_deref()
                            == Some(role.as_str())
                            && matcher.as_ref().is_none_or(|m| {
                                e["name"]
                                    .as_str()
                                    .is_some_and(|s| matches_role_name(m, compiled.as_ref(), s))
                                    || e["text"]
                                        .as_str()
                                        .is_some_and(|s| matches_role_name(m, compiled.as_ref(), s))
                            })
                    });
                let first = fitting.next();
                if nth.is_none() && fitting.next().is_some() {
                    return Err(refused("target_ambiguous"));
                }
                return first
                    .and_then(|e| e["backendNodeId"].as_u64())
                    .ok_or_else(|| refused("field_mismatch"));
            }
            let found = query(handle, selector).await?;
            if found.is_some()
                && nth.is_none()
                && query(handle, &format!("{selector} >> nth=1"))
                    .await?
                    .is_some()
            {
                return Err(refused("target_ambiguous"));
            }
            found.ok_or_else(|| refused("field_mismatch"))
        }
        Target::Point(..) | Target::ScreenshotPoint(..) => Err(refused("params_not_allowed")),
    }
}

/// The element an op works on: its walker id and the handle its document answers on.
pub(super) async fn resolve_element(
    handle: &TabHandle,
    target: &Target,
) -> Result<(TabHandle, u64), Value> {
    let id = resolve_node(handle, target).await?;
    super::super::oopif::localize(handle, id).await
}

/// [resolve_element] for a click, which may also put the focus on a sensitive field in a child frame.
pub(super) async fn resolve_clicked(
    handle: &TabHandle,
    target: &Target,
) -> Result<(TabHandle, u64), Value> {
    let id = resolve_node(handle, target).await?;
    super::super::oopif::localize_field(handle, id).await
}

#[cfg(test)]
mod tests {
    use crate::direct_cdp::test_support::*;
    use serde_json::json;

    const ROWS: &str = r#"<body><ul><li><button class="row" onclick="log.append(' one')">Row one</button></li>
<li><button class="row" onclick="log.append(' two')">Row two</button></li></ul><p id="log">log:</p><script>
for (const name of ['a', 'b']) {
  const root = document.body.appendChild(document.createElement('div')).attachShadow({mode: 'open'});
  root.innerHTML = '<button class="inside">Inside</button>';
  root.firstChild.onclick = () => log.append(' ' + name);
}</script></body>"#;

    #[tokio::test]
    async fn a_selector_that_fits_several_elements_is_refused_until_one_is_named() {
        let Some(port) = port_or_skip() else { return };
        let server = Server::start(html(ROWS)).await;
        let tab = open(&port, &server.url("/")).await;
        for (selector, refused) in [
            (".row", Some("target_ambiguous")),
            (".inside", Some("target_ambiguous")),
            (r#"role=button[name="Row"]"#, Some("target_ambiguous")),
            (".row >> nth=2", Some("field_mismatch")),
            ("role=button >> nth=1", Some("params_not_allowed")),
            (".row >> nth=0", None),
            (".row >> nth=-1", None),
            (".inside >> nth=1", None),
            (r#"role=button[name="Row"] >> nth=0"#, None),
            (r#"role=button[name="Row two"]"#, None),
        ] {
            let target = json!({"kind": "selector", "selector": selector});
            let outcome = send(
                &port,
                json!({"op": "click", "tabRef": tab, "target": target}),
            )
            .await;
            match refused {
                Some(reason) => assert_eq!(refusal(outcome), reason, "{selector}"),
                None => assert!(ok_parts(outcome).0.is_none(), "{selector}"),
            }
        }
        assert!(read_until(&port, &tab, "log: one two b one two").await);
        // Several ends of a drag are refused before its start is scrolled into view.
        let end = |selector: &str| json!({"kind": "selector", "selector": selector});
        let drag = json!({"op": "drag", "tabRef": tab, "from": end("#log"), "to": end(".row")});
        assert_eq!(refusal(send(&port, drag).await), "target_ambiguous");
        port.shutdown().await;
    }
}
