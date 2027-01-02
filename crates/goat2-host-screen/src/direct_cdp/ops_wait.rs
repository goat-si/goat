//! verify_state and wait_for (parity with the retired Node helper's conditions.ts and tabWait.ts).
//!
//! A CSS-selector or text condition waits inside the page (MutationObserver + animation frame in the
//! isolated world) instead of polling observe(); role selectors, refs, points and state checks keep the
//! observe() poll. Text counts only while it is in view. A text needle that overlaps a value the masking knows (a cookie, a masked field)
//! never gets an in-page answer: it stays on observe()'s masked path. networkIdle means a loaded page
//! whose main frame and own origin had no open request for half a second (network_record.rs).
//! wait_for_function lives in ops_wait_function.rs and dom_settle in ops_dom_settle.rs.

#[path = "ops_dom_settle.rs"]
mod dom_settle;
#[path = "ops_wait_external.rs"]
mod external;
#[path = "ops_wait_function.rs"]
mod function;

use self::external::{ExternalReadiness, refresh_external_load_readiness};
use super::dynamic_secrets::DynamicSecrets;
use super::ops_input::{
    RoleNameMatcher, Target, compile_role_regex, matches_role_name, parse_role_selector_spec,
    parse_target,
};
use super::outcome::{ok_value, refused};
use super::scripts::{self, PageWaitArgs, PageWaitClip};
use super::tab::TabHandle;
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

const STATUS_POLL_MS: u64 = 50;
const MAX_IN_PAGE_FAILURES: u32 = 20;
const MIN_SECRET_CHARS: usize = 4;
const LOAD_STATES: &[&str] = &[
    "idle",
    "loading",
    "loaded",
    "failed",
    "load",
    "domContentLoaded",
    "networkIdle",
];

/// A parsed verify_state / wait_for condition (conditions.ts parseCondition).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Condition {
    pub(crate) text: Option<String>,
    pub(crate) url_includes: Option<String>,
    pub(crate) url_glob: Option<String>,
    pub(crate) load_state: Option<String>,
    pub(crate) target: Option<Target>,
    pub(crate) enabled: Option<bool>,
    pub(crate) checked: Option<bool>,
    pub(crate) selected: Option<bool>,
    pub(crate) state: Option<String>,
    /// The current value of the target, or of any element when there is no target.
    pub(crate) value: Option<String>,
}

pub(crate) fn parse_condition(raw: Option<&Value>) -> Option<Condition> {
    let obj = raw?.as_object()?;
    let string = |k: &str| -> Option<Option<String>> {
        match obj.get(k) {
            None => Some(None),
            Some(Value::String(s)) => Some(Some(s.clone())),
            Some(_) => None,
        }
    };
    let boolean = |k: &str| -> Option<Option<bool>> {
        match obj.get(k) {
            None => Some(None),
            Some(Value::Bool(b)) => Some(Some(*b)),
            Some(_) => None,
        }
    };
    let load_state = string("loadState")?;
    if load_state
        .as_deref()
        .is_some_and(|s| !LOAD_STATES.contains(&s))
    {
        return None;
    }
    let target = match obj.get("target") {
        None => None,
        Some(raw) => Some(parse_target(Some(raw))?),
    };
    Some(Condition {
        text: string("text")?,
        url_includes: string("urlIncludes")?,
        url_glob: string("urlGlob")?,
        load_state,
        target,
        enabled: boolean("enabled")?,
        checked: boolean("checked")?,
        selected: boolean("selected")?,
        state: string("state")?,
        value: string("value")?,
    })
}

/// `*` and `?` glob over the whole value (conditions.ts globMatches).
pub(crate) fn glob_matches(pattern: &str, value: &str) -> bool {
    let (p, v): (Vec<char>, Vec<char>) = (pattern.chars().collect(), value.chars().collect());
    let (mut pi, mut vi, mut star, mut mark) = (0, 0, None, 0);
    while vi < v.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == v[vi]) {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = vi;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            vi = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn load_state_met(nav_phase: &str, expected: &str) -> bool {
    match expected {
        "load" | "domContentLoaded" | "networkIdle" => nav_phase == "loaded",
        other => nav_phase == other,
    }
}

/// Whether a text needle overlaps a known secret (pageWitness.ts textOverlapsSecret); an unreadable
/// secret list counts as an overlap.
pub(crate) fn text_overlaps_secret(needle: &str, secrets: Option<&[String]>) -> bool {
    let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let wanted = squash(needle);
    if wanted.is_empty() {
        return false;
    }
    let Some(secrets) = secrets else { return true };
    if super::redact::redact_observed_text(&wanted) != wanted {
        return true;
    }
    secrets.iter().any(|raw| {
        let value = squash(raw);
        value.chars().count() >= MIN_SECRET_CHARS
            && (wanted.contains(&value) || value.contains(&wanted))
    })
}

/// The status part of a checked condition.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Checked {
    pub(crate) met: bool,
    pub(crate) url: String,
    pub(crate) title: String,
    pub(crate) nav_phase: String,
}

/// The observed element a target names, if any.
fn find_target<'a>(
    elements: &[&'a Value],
    target: &Target,
    selector_node: Option<u64>,
) -> Option<&'a Value> {
    match target {
        Target::Ref(id) => elements
            .iter()
            .find(|e| e["backendNodeId"].as_u64() == Some(*id))
            .copied(),
        Target::Selector(s) => match parse_role_selector_spec(s) {
            Some((role, matcher)) => {
                let compiled = match &matcher {
                    Some(RoleNameMatcher::Regex { source, flags }) => {
                        compile_role_regex(source, flags)
                    }
                    _ => None,
                };
                let invalid_regex =
                    matches!(matcher, Some(RoleNameMatcher::Regex { .. })) && compiled.is_none();
                if invalid_regex {
                    None
                } else {
                    elements
                        .iter()
                        .find(|e| {
                            e["role"].as_str().map(str::to_ascii_lowercase).as_deref()
                                == Some(role.as_str())
                                && matcher.as_ref().is_none_or(|m| {
                                    e["name"].as_str().is_some_and(|text| {
                                        matches_role_name(m, compiled.as_ref(), text)
                                    }) || e["text"].as_str().is_some_and(|text| {
                                        matches_role_name(m, compiled.as_ref(), text)
                                    })
                                })
                        })
                        .copied()
                }
            }
            None => selector_node.and_then(|id| {
                elements
                    .iter()
                    .find(|e| e["backendNodeId"].as_u64() == Some(id))
                    .copied()
            }),
        },
        Target::Point(x, y) | Target::ScreenshotPoint(x, y) => elements
            .iter()
            .find(|e| {
                let b = &e["bounds"];
                match (
                    b["x"].as_f64(),
                    b["y"].as_f64(),
                    b["width"].as_f64(),
                    b["height"].as_f64(),
                ) {
                    (Some(bx), Some(by), Some(w), Some(h)) => {
                        *x >= bx && *x <= bx + w && *y >= by && *y <= by + h
                    }
                    _ => false,
                }
            })
            .copied(),
    }
}

/// Whether an observed element is outside the viewport or covered.
fn out_of_sight(element: &Value) -> bool {
    element["states"].as_array().is_some_and(|states| {
        states
            .iter()
            .any(|s| matches!(s.as_str(), Some("offscreen" | "occluded")))
    })
}

/// Whether a value condition asks about a value the masking hides: it is then never met, so it cannot be
/// used to guess one. An unreadable secret list hides every value.
fn value_is_secret(wanted: &str, secrets: Option<&[String]>) -> bool {
    let Some(secrets) = secrets else { return true };
    super::redact::redact_observed_text(wanted) != wanted
        || secrets.iter().any(|secret| {
            !secret.is_empty()
                && (secret == wanted
                    || (secret.chars().count() >= MIN_SECRET_CHARS
                        && wanted.contains(secret.as_str())))
        })
}

/// Whether the value part of a condition holds. With a target it is that element's current value; without
/// one, some element shows exactly this text, name or chosen option.
async fn value_met(
    handle: &TabHandle,
    condition: &Condition,
    observation: Option<&Value>,
    selector_node: Option<u64>,
) -> bool {
    let (Some(wanted), Some(observation)) = (&condition.value, observation) else {
        return true;
    };
    let known = super::ops::known_and_seen_secrets(handle)
        .await
        .map(|k| k.secret_values());
    if value_is_secret(wanted, known.as_deref()) {
        return false;
    }
    let elements: Vec<&Value> = observation["elements"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let shows = |e: &Value| {
        e["field"]["selected"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == wanted.as_str()))
            || e["text"] == wanted.as_str()
            || e["name"] == wanted.as_str()
    };
    let Some(target) = &condition.target else {
        return elements.into_iter().any(shows);
    };
    // A missing element was judged by the rest of the condition (hidden and detached accept it).
    let Some(element) = find_target(&elements, target, selector_node) else {
        return true;
    };
    let Some(node) = element["backendNodeId"].as_u64() else {
        return false;
    };
    let field = &element["field"];
    let is_chosen = || {
        let chosen = field["selected"].as_array();
        chosen.is_some_and(|all| all.iter().any(|label| label == wanted.as_str()))
    };
    let holds_page_text =
        field.is_null() || field["kind"] == "contenteditable" || field["kind"] == "select";
    if holds_page_text && !sees_all_dots(handle).await {
        return element["text"] == wanted.as_str()
            || field["value"] == wanted.as_str()
            || is_chosen();
    }
    let answer = handle
        .call_world(
            scripts::MATCH_VALUE_BY_ID_FN,
            &[json!({"backendNodeId": node, "value": wanted})],
        )
        .await;
    match answer.as_ref().ok().and_then(Value::as_str) {
        Some("match") => true,
        // An element of another process or a closed shadow tree: only what observe() read of it is known.
        Some("not_found") => is_chosen() || field.is_null() && element["text"] == wanted.as_str(),
        _ => false,
    }
}

/// Whether the page script can tell every text that is drawn as dots. Where it cannot, only the masked observation may
/// answer: what the script says to a guess that holds a part of such a text would tell whether it is right.
async fn sees_all_dots(handle: &TabHandle) -> bool {
    let hidden = Box::pin(super::pierce::closed_slot_secrets(handle)).await;
    hidden.is_some_and(|hidden| hidden.is_empty())
}

/// What the page answers to a text that it does not hold. A wait that may not ask about its own text says this instead, so
/// that a right guess of a hidden text reads like a wrong one.
async fn answer_to_wrong_text(
    handle: &TabHandle,
    args: &PageWaitArgs,
) -> Option<scripts::PageWaitResult> {
    let mut args = args.clone();
    args.text.replace("\u{f0000}\u{f0001}".to_owned())?;
    let args = [serde_json::to_value(&args).ok()?];
    let answer = handle.call_world(scripts::PAGE_WAIT_FN, &args).await.ok()?;
    scripts::parse_page_wait_result(&answer)
}

/// Why a wait for a text ran out, by one rule for every text. Whether a text overlaps a secret decides who looks for it,
/// and must not show in the answer.
async fn why_unmet(
    handle: &TabHandle,
    condition: &Condition,
    args: &PageWaitArgs,
) -> Option<scripts::PageWaitResult> {
    let status = status_check(handle, condition).await?;
    if !status.met {
        return None;
    }
    answer_to_wrong_text(handle, args).await
}

fn shows_text(element: &Value, needle: &str) -> bool {
    !out_of_sight(element)
        && ["text", "name"]
            .iter()
            .any(|key| element[*key].as_str().is_some_and(|t| t.contains(needle)))
}

/// Whether a text is in view, as far as the page itself can say: it knows exactly which words are, also of a text the
/// observation cut short or shows only in part. None keeps the observation's answer. The page is never asked about text
/// that overlaps a secret, and it does not read frames, closed shadow roots and most names: what it did not find, and an
/// out-of-view text that a name or a frame shows too, stay as observed.
async fn page_text_in_view(
    handle: &TabHandle,
    observation: Option<&Value>,
    needle: &str,
) -> Option<bool> {
    let observation = observation?;
    let known = super::ops::known_and_seen_secrets(handle)
        .await
        .map(|k| k.secret_values());
    if text_overlaps_secret(needle, known.as_deref()) {
        return None;
    }
    if !sees_all_dots(handle).await {
        return None;
    }
    let args = PageWaitArgs {
        text: Some(needle.to_owned()),
        ..Default::default()
    };
    let args = [serde_json::to_value(&args).ok()?];
    let read = handle.call_world(scripts::PAGE_WAIT_FN, &args).await.ok()?;
    let page = scripts::parse_page_wait_result(&read)?;
    if page.met {
        return Some(true);
    }
    let main_frame = &observation["frames"][0]["frameId"];
    let own_text_only = observation["elements"].as_array()?.iter().all(|e| {
        !shows_text(e, needle)
            || e["frameId"] == *main_frame && e["text"].as_str().is_some_and(|t| t.contains(needle))
    });
    (own_text_only && page.reason.as_deref() == Some("text_offscreen")).then_some(false)
}

/// conditions.ts evaluateCondition over a status and an optional observation.
pub(crate) fn evaluate_condition(
    status: (&str, &str, &str),
    condition: &Condition,
    observation: Option<&Value>,
    selector_node: Option<u64>,
) -> Checked {
    let (url, title, nav_phase) = status;
    let mut met = condition
        .load_state
        .as_deref()
        .is_none_or(|s| load_state_met(nav_phase, s));
    met = met
        && condition
            .url_includes
            .as_deref()
            .is_none_or(|u| url.contains(u));
    met = met
        && condition
            .url_glob
            .as_deref()
            .is_none_or(|g| glob_matches(g, url));
    let elements: Vec<&Value> = observation
        .and_then(|o| o["elements"].as_array())
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    if met && let (Some(needle), Some(_)) = (&condition.text, observation) {
        // Text a person can see now, as on Desktop: never the page title, never text out of view or covered.
        met = elements.iter().any(|e| shows_text(e, needle));
    }
    if met && let (Some(target), Some(_)) = (&condition.target, observation) {
        let element = find_target(&elements, target, selector_node);
        met = match element {
            None => matches!(condition.state.as_deref(), Some("hidden" | "detached")),
            Some(el) => {
                let states: Vec<&str> = el["states"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let has = |s: &str| states.contains(&s);
                let mut ok = condition.enabled.is_none_or(|want| has("disabled") != want);
                if ok && let Some(want) = condition.checked {
                    let checked = el["field"]["checked"]
                        .as_bool()
                        .unwrap_or_else(|| has("checked"));
                    ok = checked == want;
                }
                ok = ok
                    && condition
                        .selected
                        .is_none_or(|want| has("selected") == want);
                if ok && let Some(state) = condition.state.as_deref() {
                    ok = match state {
                        "visible" => !has("offscreen") && !has("occluded"),
                        "hidden" => has("offscreen") || has("occluded"),
                        "detached" => false,
                        "attached" => true,
                        other => has(other),
                    };
                }
                ok
            }
        };
    }
    Checked {
        met,
        url: url.to_owned(),
        title: title.to_owned(),
        nav_phase: nav_phase.to_owned(),
    }
}

async fn status_of(handle: &TabHandle) -> Option<(String, String, String)> {
    let (raw_url, raw_title, phase) =
        handle.with_tab(|t| (t.url.clone(), t.title.clone(), t.nav_phase.to_owned()))?;
    // Conditions match the URL and title as they may leave the host, so a condition can never test
    // for a secret the reply would hide.
    let (url, title) = super::ops_nav::safe_page_text(handle, &raw_url, &raw_title).await;
    Some((url, title, phase))
}

/// Whether a networkIdle condition holds now; every other condition has nothing to ask here.
fn network_idle_met(handle: &TabHandle, condition: &Condition) -> bool {
    condition.load_state.as_deref() != Some("networkIdle")
        || handle.with_tab(|t| t.nav_phase == "loaded" && t.network.is_quiet(Instant::now()))
            == Some(true)
}

async fn status_check(handle: &TabHandle, condition: &Condition) -> Option<Checked> {
    let dom_content_loaded = match refresh_external_load_readiness(handle, condition).await {
        ExternalReadiness::Checked { dom_content_loaded } => dom_content_loaded,
        ExternalReadiness::Closed => return None,
    };
    let (url, title, phase) = status_of(handle).await?;
    let eval_phase = if dom_content_loaded
        && condition.load_state.as_deref() == Some("domContentLoaded")
        && phase == "loading"
    {
        "loaded"
    } else {
        phase.as_str()
    };
    let status_only = Condition {
        load_state: condition.load_state.clone(),
        url_includes: condition.url_includes.clone(),
        url_glob: condition.url_glob.clone(),
        ..Default::default()
    };
    let mut checked = evaluate_condition((&url, &title, eval_phase), &status_only, None, None);
    checked.nav_phase = phase;
    checked.met = checked.met && network_idle_met(handle, condition);
    Some(checked)
}

async fn check_full(handle: &TabHandle, condition: &Condition) -> Option<Checked> {
    let dom_content_loaded = match refresh_external_load_readiness(handle, condition).await {
        ExternalReadiness::Checked { dom_content_loaded } => dom_content_loaded,
        ExternalReadiness::Closed => return None,
    };
    let (url, title, phase) = status_of(handle).await?;
    let eval_phase = if dom_content_loaded
        && condition.load_state.as_deref() == Some("domContentLoaded")
        && phase == "loading"
    {
        "loaded"
    } else {
        phase.as_str()
    };
    let needs_observe =
        condition.text.is_some() || condition.target.is_some() || condition.value.is_some();
    let mut observation = None;
    let mut selector_node = None;
    if needs_observe {
        let limits = super::redact::lower_limits(None);
        observation = Some(
            super::ops::observe_value(handle, &limits, None)
                .await
                .ok()?
                .0,
        );
        if let Some(Target::Selector(s)) = &condition.target
            && parse_role_selector_spec(s).is_none()
        {
            selector_node = handle
                .call_world(scripts::QUERY_SELECTOR_FN, &[json!(s)])
                .await
                .ok()
                .and_then(|v| v.as_u64());
        }
    }
    let scaled_condition = match &condition.target {
        Some(Target::ScreenshotPoint(x, y)) => {
            // The page moved on since the screenshot: its pixels name nothing on this one.
            let Some((sx, sy, ox, oy)) = handle.with_tab(|t| t.screenshot_scale).flatten() else {
                return Some(Checked {
                    met: false,
                    url,
                    title,
                    nav_phase: phase,
                });
            };
            let mut next = condition.clone();
            next.target = Some(Target::Point(
                (*x * sx + ox).round(),
                (*y * sy + oy).round(),
            ));
            Some(next)
        }
        _ => None,
    };
    let mut resolved = scaled_condition.as_ref().unwrap_or(condition).clone();
    let mut text_met = true;
    if let Some(needle) = &condition.text
        && let Some(in_view) = page_text_in_view(handle, observation.as_ref(), needle).await
    {
        text_met = in_view;
        resolved.text = None;
    }
    let mut checked = evaluate_condition(
        (&url, &title, eval_phase),
        &resolved,
        observation.as_ref(),
        selector_node,
    );
    checked.nav_phase = phase;
    checked.met = checked.met
        && text_met
        && network_idle_met(handle, condition)
        && value_met(
            handle,
            scaled_condition.as_ref().unwrap_or(condition),
            observation.as_ref(),
            selector_node,
        )
        .await;
    Some(checked)
}

fn in_page_args(condition: &Condition) -> Option<PageWaitArgs> {
    // Values are compared on the masked path only.
    if condition.value.is_some() {
        return None;
    }
    let selector = match &condition.target {
        None => None,
        Some(Target::Selector(s)) if parse_role_selector_spec(s).is_none() => Some(s.clone()),
        Some(_) => return None,
    };
    if selector.is_none() && condition.text.is_none() {
        return None;
    }
    let has_target = selector.is_some();
    Some(PageWaitArgs {
        selector,
        text: condition.text.clone(),
        state: condition.state.clone().filter(|_| has_target),
        enabled: condition.enabled.filter(|_| has_target),
        checked: condition.checked.filter(|_| has_target),
        selected: condition.selected.filter(|_| has_target),
        ..Default::default()
    })
}

async fn probe_admitted_oopifs(
    args: &PageWaitArgs,
    admitted: &[super::oopif::AdmittedWaitFrame],
    swept: Option<&std::collections::HashMap<String, Option<super::ops_logs::Covered>>>,
    negative_state: bool,
) -> Option<(String, scripts::PageWaitResult)> {
    if admitted.is_empty() {
        return None;
    }
    let mut best: Option<(String, scripts::PageWaitResult)> = None;
    for frame in admitted {
        if let Some(frames) = swept
            && (!frames.contains_key(&frame.frame_id) || !sees_all_dots(&frame.handle).await)
        {
            continue;
        }
        let mut child_args = args.clone();
        child_args.timeout_ms = 0;
        child_args.allow_same_origin_frames = Some(false);
        child_args.admitted_origins = None;
        child_args.admitted_frames =
            (!frame.admitted_subframes.is_empty()).then(|| frame.admitted_subframes.clone());
        child_args.offset_x = Some(frame.offset_x);
        child_args.offset_y = Some(frame.offset_y);
        child_args.scale = Some(frame.scale);
        child_args.clip = frame.clip.map(|[left, top, right, bottom]| PageWaitClip {
            left,
            top,
            right,
            bottom,
        });
        let Ok(val) = serde_json::to_value(&child_args) else {
            continue;
        };
        let Some(res) = frame
            .handle
            .call_world(scripts::PAGE_WAIT_FN, &[val])
            .await
            .ok()
            .and_then(|v| scripts::parse_page_wait_result(&v))
        else {
            continue;
        };
        if negative_state {
            if !res.met {
                return Some((frame.frame_id.clone(), res));
            }
        } else if res.met {
            return Some((frame.frame_id.clone(), res));
        } else if best.is_none() || res.reason.as_deref() == Some("text_offscreen") {
            best = Some((frame.frame_id.clone(), res));
        }
    }
    best
}

fn met_value(checked: &Checked, elapsed: Duration) -> Value {
    ok_value(
        json!({"status": "met", "met": true, "url": checked.url, "title": checked.title, "navPhase": checked.nav_phase, "elapsedMs": elapsed.as_millis() as u64}),
        false,
    )
}

fn timeout_value(
    checked: &Checked,
    elapsed: Duration,
    diag: Option<&scripts::PageWaitResult>,
) -> Value {
    let mut value = json!({"status": "timeout", "met": false, "url": checked.url, "title": checked.title, "navPhase": checked.nav_phase, "elapsedMs": elapsed.as_millis() as u64});
    if let Some(diag) = diag {
        if let Some(reason) = &diag.reason {
            value["reason"] = json!(reason);
        }
        if let Some(matched) = diag.selector_matched {
            value["selectorMatched"] = json!(matched);
        }
    }
    ok_value(value, false)
}

async fn wait_for(handle: &TabHandle, condition: &Condition, timeout_ms: Option<u64>) -> Value {
    let started = Instant::now();
    let budget = Duration::from_millis(
        timeout_ms
            .unwrap_or(scripts::DEFAULT_WAIT_FOR_MS)
            .min(scripts::MAX_PAGE_WAIT_MS),
    );
    let until = (started + budget).min(handle.deadline);
    let left = || until.saturating_duration_since(Instant::now());
    let expired = || Instant::now() >= handle.deadline;
    if let Some(Target::Selector(s)) = &condition.target
        && scripts::wait_selector_reads_attribute_text(s)
    {
        return refused("params_not_allowed");
    }
    let args = in_page_args(condition);
    let text_fenced = |known: Option<DynamicSecrets>| {
        let known = known.map(|k| k.secret_values());
        args.as_ref()
            .and_then(|a| a.text.as_deref())
            .is_some_and(|t| text_overlaps_secret(t, known.as_deref()))
    };
    let has_text = args.as_ref().is_some_and(|args| args.text.is_some());
    let invalid = |answer: &scripts::PageWaitResult| {
        has_text && answer.reason.as_deref() == Some("invalid_selector")
    };
    // A broken selector ends every wait at once, whatever its text is.
    if let Some(args) = args.as_ref().filter(|args| args.selector.is_some())
        && let Some(answer) = answer_to_wrong_text(handle, args).await.filter(invalid)
    {
        let Some(last) = status_check(handle, condition).await else {
            return refused("tab_closed");
        };
        let spent = started.elapsed().min(budget);
        return timeout_value(&Checked { met: false, ..last }, spent, Some(&answer));
    }
    if let Some(args) = args.clone()
        && !text_fenced(super::ops::known_secrets(handle).await)
        && (!has_text || sees_all_dots(handle).await)
    {
        let mut diag = None;
        let mut failures = 0;
        let mut first = true;
        while first || !left().is_zero() {
            first = false;
            if expired() {
                return refused("expired");
            }
            let Some(status) = status_check(handle, condition).await else {
                return refused("tab_closed");
            };
            if !status.met {
                if left().is_zero() {
                    break;
                }
                tokio::time::sleep(left().min(Duration::from_millis(STATUS_POLL_MS))).await;
                continue;
            }
            let admitted = super::oopif::admitted_wait_frames(handle).await;
            let mut call = args.clone();
            let negative_state = matches!(call.state.as_deref(), Some("hidden" | "detached"));
            if !admitted.is_empty() {
                call.admitted_frames = Some(
                    admitted
                        .iter()
                        .map(|f| scripts::PageWaitFrameRule {
                            origin: Some(f.origin.clone()),
                            src: Some(f.url.clone()),
                        })
                        .collect(),
                );
            }
            call.timeout_ms = left().min(Duration::from_millis(200)).as_millis() as u64;
            let call_args = [serde_json::to_value(&call).unwrap_or(Value::Null)];
            let wait = handle.call_world(scripts::PAGE_WAIT_FN, &call_args);
            let res = tokio::time::timeout(left() + Duration::from_millis(100), wait)
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|v| scripts::parse_page_wait_result(&v));
            if expired() {
                return refused("expired");
            }
            let Some(mut res) = res else {
                failures += 1;
                if failures > MAX_IN_PAGE_FAILURES {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
                continue;
            };
            let swept = if has_text && !admitted.is_empty() {
                Some(super::oopif::sweep_secrets(handle).await)
            } else {
                None
            };
            let pre_secrets = if admitted.is_empty() {
                super::ops::known_secrets(handle).await
            } else {
                super::ops::known_and_seen_secrets(handle).await
            };
            let mut fenced_now = text_fenced(pre_secrets);
            let mut probed_child = false;
            let mut matched_child: Option<String> = None;
            if !fenced_now && !admitted.is_empty() && (negative_state == res.met) {
                probed_child = true;
                if let Some((frame_id, child_res)) =
                    probe_admitted_oopifs(&args, &admitted, swept.as_ref(), negative_state).await
                    && (child_res.met != res.met
                        || (!res.met && child_res.reason.as_deref() == Some("text_offscreen")))
                {
                    matched_child = Some(frame_id);
                    res = child_res;
                }
            }
            // Re-check after child probes; fail closed if post-sweep drops a matched/admitted frame or sees a new secret.
            if !fenced_now && probed_child && has_text {
                let post_swept = super::oopif::sweep_secrets(handle).await;
                let covered = match &matched_child {
                    Some(id) => post_swept.contains_key(id),
                    None => admitted
                        .iter()
                        .all(|f| post_swept.contains_key(&f.frame_id)),
                };
                fenced_now =
                    !covered || text_fenced(super::ops::known_and_seen_secrets(handle).await);
            }
            // Decided before anything in the answer counts: a page can get such a text during the wait.
            let hides_words = has_text && !sees_all_dots(handle).await;
            if hides_words || invalid(&res) || fenced_now {
                failures = MAX_IN_PAGE_FAILURES + 1;
                break;
            }
            let met = res.met;
            diag = Some(res);
            if !met {
                if diag.as_ref().and_then(|d| d.reason.as_deref()) == Some("invalid_selector")
                    || left().is_zero()
                {
                    break;
                }
                continue;
            }
            if let Some(again) = status_check(handle, condition).await
                && again.met
            {
                return met_value(&again, started.elapsed());
            }
        }
        if expired() {
            return refused("expired");
        }
        if failures <= MAX_IN_PAGE_FAILURES {
            let last = if args.text.is_some() {
                check_full(handle, condition).await
            } else {
                status_check(handle, condition).await
            };
            let Some(last) = last else {
                return refused("tab_closed");
            };
            if last.met && args.text.is_some() {
                return met_value(&last, started.elapsed());
            }
            // Only a text that the page shows to everyone is out of view.
            let offscreen = |answer: &scripts::PageWaitResult| {
                answer.reason.as_deref() == Some("text_offscreen")
            };
            if has_text && !diag.as_ref().is_some_and(offscreen) {
                diag = why_unmet(handle, condition, &args).await;
            }
            let spent = started.elapsed().min(budget);
            return timeout_value(&Checked { met: false, ..last }, spent, diag.as_ref());
        }
    }
    let max_polls = budget.as_millis() as u64 / 100 + 2;
    let mut polls = 0;
    loop {
        if expired() {
            return refused("expired");
        }
        let changed = handle.with_tab(|t| t.changed.clone());
        let notified = changed.as_ref().map(|c| c.notified());
        let Some(checked) = check_full(handle, condition).await else {
            return refused("tab_closed");
        };
        if checked.met {
            return met_value(&checked, started.elapsed());
        }
        if left().is_zero() || polls >= max_polls {
            let answer = match &args {
                Some(args) => why_unmet(handle, condition, args).await,
                None => None,
            };
            let spent = started.elapsed().min(budget);
            return timeout_value(&checked, spent, answer.as_ref());
        }
        let step = left().min(Duration::from_millis(100));
        match notified {
            Some(notified) => {
                if tokio::time::timeout(step, notified).await.is_err() {
                    polls += 1;
                }
            }
            None => {
                tokio::time::sleep(step).await;
                polls += 1;
            }
        }
    }
}

/// Whether the condition names a screenshot pixel although the tab has no current screenshot.
fn names_stale_screenshot(handle: &TabHandle, condition: &Condition) -> bool {
    matches!(condition.target, Some(Target::ScreenshotPoint(..)))
        && handle.with_tab(|t| t.screenshot_scale.is_none()) == Some(true)
}

/// Runs one wait op.
pub(crate) async fn run(handle: &TabHandle, op: &str, request: &Map<String, Value>) -> Value {
    let asked = Instant::now();
    // Without its requests a tab would always look idle. A busy page may take the whole wait to answer.
    if request
        .get("condition")
        .is_some_and(|c| c["loadState"] == "networkIdle")
    {
        let wait = request.get("timeoutMs").and_then(Value::as_u64);
        let wait = Duration::from_millis(wait.unwrap_or(0).min(scripts::MAX_PAGE_WAIT_MS));
        let budget = wait.max(super::ops_network::RECORD_BUDGET);
        if let Err(refusal) = super::ops_network::ensure_recording(handle, budget).await {
            return refusal;
        }
    }
    match op {
        "verify_state" => {
            let Some(condition) = parse_condition(request.get("condition")) else {
                return refused("params_not_allowed");
            };
            if names_stale_screenshot(handle, &condition) {
                return refused("stale_reference");
            }
            match check_full(handle, &condition).await {
                Some(c) => ok_value(
                    json!({"met": c.met, "url": c.url, "title": c.title, "navPhase": c.nav_phase}),
                    false,
                ),
                None => refused("unavailable"),
            }
        }
        "wait_for" => {
            let condition = parse_condition(request.get("condition"));
            let timeout = match request.get("timeoutMs") {
                None => Some(None),
                Some(v) => v.as_u64().map(Some),
            };
            let (Some(condition), Some(timeout)) = (condition, timeout) else {
                return refused("params_not_allowed");
            };
            if Instant::now() >= handle.deadline {
                return refused("expired");
            }
            if names_stale_screenshot(handle, &condition) {
                return refused("stale_reference");
            }
            // Asking counts as waiting.
            let spent = asked.elapsed().as_millis() as u64;
            let left = timeout.unwrap_or(scripts::DEFAULT_WAIT_FOR_MS);
            wait_for(handle, &condition, Some(left.saturating_sub(spent))).await
        }
        "wait_for_function" => function::run(handle, request).await,
        "dom_settle" => dom_settle::run(handle, request).await,
        _ => refused("unsupported_op"),
    }
}

#[cfg(test)]
#[path = "ops_wait_tests.rs"]
mod tests;
