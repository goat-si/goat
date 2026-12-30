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

/// The observe-walker id of a ref, role selector or CSS selector target.
pub(crate) async fn resolve_node(handle: &TabHandle, target: &Target) -> Result<u64, Value> {
    match target {
        Target::Ref(id) => Ok(*id),
        Target::Selector(selector) => {
            if let Some((role, matcher)) = parse_role_selector_spec(selector) {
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
                return observation["elements"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|e| {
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
                    })
                    .and_then(|e| e["backendNodeId"].as_u64())
                    .ok_or_else(|| refused("field_mismatch"));
            }
            match handle
                .call_world(scripts::QUERY_SELECTOR_FN, &[json!(selector)])
                .await
            {
                Ok(Value::Number(n)) => {
                    let id = n.as_u64().ok_or_else(|| refused("field_mismatch"))?;
                    if in_open_frames(handle, id).await {
                        Ok(id)
                    } else {
                        Err(refused("field_mismatch"))
                    }
                }
                Ok(_) | Err(OpError::Failed) => Err(refused("field_mismatch")),
                Err(OpError::Expired) => Err(refused("expired")),
                Err(OpError::Closed) => Err(refused("tab_closed")),
            }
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
