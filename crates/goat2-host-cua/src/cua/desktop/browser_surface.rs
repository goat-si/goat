//! Browser desktop surface guard, ported from BrowserAppSurfaceGuard.ts @ 905c3e48af9.
use super::bound::BoundWindow;
use super::observe_depth::{strip_partial_note, structure_problem};
use super::observe_read::listed_of;
use super::tree_text::{parse_tree, repeated_indexes};
use crate::screen::app_port::{AppError, Effect};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};

const NEXT: &str =
    "Use screen.tab() or screen.openTab({ url }) to navigate and interact with web pages over CDP.";
const NEXT_ELEMENT: &str = "Observe the window and pass the element with the call, such as app.type(text, n) with an edit field or app.press(key, n).";
const NEXT_READ: &str = "Call app.observe() again and use the element from that read. Every input and app.bringToFront() end the read before it.";
#[derive(Debug, Clone)]
struct Node {
    role: String,
    subrole: String,
}
#[derive(Debug, Clone)]
struct Target {
    node: Node,
    label: String,
    identifier: String,
    ancestors: Vec<Node>,
    complete: bool,
}
#[derive(Debug, Clone)]
pub struct Read {
    targets: HashMap<String, Target>,
    focused: Option<String>,
}
pub type Reads = VecDeque<(String, Read)>;
fn text<'a>(m: &'a Map<String, Value>, key: &str) -> &'a str {
    m.get(key).and_then(Value::as_str).unwrap_or("")
}
fn index(m: &Map<String, Value>, key: &str) -> Option<usize> {
    let n = m.get(key)?.as_u64()?;
    (n <= 9_007_199_254_740_991).then_some(n as usize)
}
fn node(m: &Map<String, Value>) -> Node {
    Node {
        role: text(m, "role").into(),
        subrole: text(m, "subrole").into(),
    }
}
fn bare(s: &str) -> String {
    let s = s.trim().to_lowercase();
    s.strip_prefix("ax").unwrap_or(&s).into()
}
fn web(s: &str) -> bool {
    matches!(
        bare(s).as_str(),
        "webarea" | "documentweb" | "document_web" | "document web"
    )
}
fn native(n: &Node) -> bool {
    bare(&n.role) == "sheet"
        || (bare(&n.role) == "window"
            && matches!(bare(&n.subrole).as_str(), "dialog" | "systemdialog"))
}
fn edit_field(role: &str) -> bool {
    matches!(role, "textfield" | "combobox" | "searchfield" | "edit")
}
const WINDOWS_BROWSERS: [&str; 6] = ["arc", "brave", "chrome", "chromium", "firefox", "msedge"];
/// The program of a Windows app, which the driver names by the path of its exe.
fn windows_program(b: &BoundWindow) -> Option<String> {
    let id = b.bundle_id.as_deref().unwrap_or(&b.app_id);
    let name = id.trim().rsplit(['\\', '/']).next()?.to_lowercase();
    name.strip_suffix(".exe").map(str::to_owned)
}
/// A row of a Windows tree in the terms of the rules below. A Document shows a page, and a window
/// inside the browser window is one of its dialogs.
fn windows_node(role: &str, nested: bool) -> Node {
    let (role, subrole) = match bare(role).as_str() {
        "document" => ("AXWebArea", ""),
        "window" if nested => ("AXWindow", "dialog"),
        _ => (role, ""),
    };
    Node {
        role: role.into(),
        subrole: subrole.into(),
    }
}
pub fn is_browser(b: &BoundWindow) -> bool {
    // A web app shim shows web pages too; it is refused before binding, and if one ever slips
    // through it gets the browser surface rules as well.
    if b.bundle_id
        .as_deref()
        .is_some_and(super::webapp_shim::is_shim)
    {
        return true;
    }
    let id = b
        .bundle_id
        .as_deref()
        .unwrap_or(&b.app_id)
        .trim()
        .to_lowercase();
    let name = b.app_id.trim().to_lowercase();
    windows_program(b).is_some_and(|p| WINDOWS_BROWSERS.contains(&p.as_str()))
        || [
            "com.google.chrome",
            "com.google.chrome.canary",
            "com.brave.browser",
            "com.microsoft.edgemac",
            "company.thebrowser.browser",
            "com.apple.safari",
            "com.apple.safaritechnologypreview",
            "org.mozilla.firefox",
            "org.chromium.chromium",
        ]
        .contains(&id.as_str())
        || [
            "google chrome",
            "google chrome canary",
            "brave browser",
            "microsoft edge",
            "arc",
            "safari",
            "safari technology preview",
            "firefox",
            "chromium",
        ]
        .contains(&name.as_str())
}
/// Driver browser tools excluded from the desktop app surface (aligned with the 66-tool surface,
/// including `browser_key`). Web page interaction must go through `screen.tab()` over CDP.
pub const EXCLUDED_BROWSER_TOOLS: &[&str] = &[
    "browser_click",
    "browser_dialog",
    "browser_download",
    "browser_fill_secret",
    "browser_key",
    "browser_motion_policy",
    "browser_navigate",
    "browser_pointer",
    "browser_prepare",
    "browser_select",
    "browser_set_input_files",
    "browser_type",
    "get_browser_state",
    "page",
];

/// Returns `true` when `tool` is an excluded driver browser tool (such as `browser_key`).
pub fn is_excluded_browser_tool(tool: &str) -> bool {
    EXCLUDED_BROWSER_TOOLS.contains(&tool)
}

pub fn guarded(method: &str) -> bool {
    matches!(
        method,
        "click"
            | "right_click"
            | "drag"
            | "scroll"
            | "hover"
            | "move_cursor"
            | "type_text"
            | "type_secret"
            | "set_value"
            | "press_key"
            | "select_text"
            | "select_option"
    )
}
fn read(state: &Map<String, Value>, whole: bool, windows: bool) -> Read {
    let entries: Vec<Map<String, Value>> = state
        .get("elements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .cloned()
        .collect();
    let by_index: HashMap<usize, &Map<String, Value>> = entries
        .iter()
        .filter_map(|e| Some((index(e, "element_index")?, e)))
        .collect();
    let raw = strip_partial_note(text(state, "tree_markdown")).tree;
    let usable = whole
        && state.get("degraded") != Some(&Value::Bool(true))
        && !raw.trim().is_empty()
        && structure_problem(&raw, &listed_of(&entries)).is_none();
    let mut chains = HashMap::new();
    let mut stack: Vec<super::tree_text::TreeLine> = Vec::new();
    let lines = parse_tree(&raw);
    let repeated = repeated_indexes(&lines);
    for line in lines {
        while stack.last().is_some_and(|x| x.depth >= line.depth) {
            stack.pop();
        }
        if let Some(i) = line.index {
            let root = stack.first().unwrap_or(&line);
            let mut nearest = None;
            let consistent = stack.iter().chain(std::iter::once(&line)).all(|n| {
                let Some(i) = n.index else { return true };
                let entry = by_index.get(&i);
                let valid = entry.is_some_and(|e| {
                    text(e, "role") == n.role
                        && index(e, "parent_index").is_none_or(|p| Some(p) == nearest)
                });
                nearest = Some(i);
                valid
            });
            let valid = usable
                && stack.iter().enumerate().all(|(i, n)| n.depth == 2 * i)
                && line.depth == 2 * stack.len()
                && root.depth == 0
                && matches!(bare(&root.role).as_str(), "window" | "sheet")
                && consistent;
            chains.insert(i, (stack.clone(), valid));
        }
        stack.push(line);
    }
    let mut targets = HashMap::new();
    // The tabs come after the page, so a read that was cut may miss them.
    let tabbed = state.get("truncated") == Some(&Value::Bool(true))
        || entries.iter().any(|e| {
            bare(text(e, "role")) == "tabitem"
                && e.get("in_web_content") != Some(&Value::Bool(true))
        });
    for entry in &entries {
        let Some(token) = entry.get("element_token").and_then(Value::as_str) else {
            continue;
        };
        let idx = index(entry, "element_index");
        // Windows names are written with their line breaks, so page text can look like another row.
        let chain = idx
            .filter(|i| !windows || !repeated.contains(i))
            .and_then(|i| chains.get(&i));
        let mut seen = HashSet::new();
        if let Some(i) = idx {
            seen.insert(i);
        }
        let mut parent = index(entry, "parent_index");
        let mut structured = Vec::new();
        for _ in 0..64 {
            let Some(p) = parent else { break };
            if !seen.insert(p) {
                break;
            };
            let Some(e) = by_index.get(&p) else { break };
            structured.push(node(e));
            parent = index(e, "parent_index");
        }
        let complete = chain.is_some_and(|c| c.1);
        let mut ancestors = if let Some(chain) = chain.filter(|c| c.1) {
            chain
                .0
                .iter()
                .rev()
                .map(|l| Node {
                    role: l.role.clone(),
                    subrole: l
                        .index
                        .and_then(|i| by_index.get(&i))
                        .map_or("", |e| text(e, "subrole"))
                        .into(),
                })
                .collect()
        } else {
            Vec::new()
        };
        ancestors.extend(structured);
        if !complete && chain.is_some_and(|c| c.0.iter().any(|l| web(&l.role))) {
            ancestors.push(Node {
                role: "AXWebArea".into(),
                subrole: String::new(),
            });
        }
        let mut target = Target {
            node: node(entry),
            label: text(entry, "label").into(),
            identifier: text(entry, "identifier").into(),
            ancestors,
            complete,
        };
        if windows {
            // The Windows driver leaves unnamed containers out of its tree, so depth proves nothing
            // there. It marks every element that lies in a page instead.
            target.node = windows_node(&target.node.role, false);
            // Chromium calls its own controls view_<n>. Of its edit fields, only the address bar
            // lies right in the main pane of a window with tabs. The find bar has a pane of its
            // own, and a dialog has a window.
            let id = text(entry, "automation_id");
            let main_pane = chain.is_some_and(|c| {
                let pane = |l: &&super::tree_text::TreeLine| bare(&l.role) == "pane";
                c.0.iter().filter(pane).count() == 1
            });
            let address = tabbed && main_pane && id.starts_with("view_");
            target.identifier = if address { "omnibox" } else { id }.into();
            target.ancestors = chain
                .into_iter()
                .flat_map(|c| c.0.iter().enumerate())
                .map(|(at, line)| windows_node(&line.role, at > 0))
                .collect();
            if entry.get("in_web_content") == Some(&Value::Bool(true)) {
                target.ancestors.push(windows_node("Document", false));
            }
            target.complete = whole
                && chain.is_some()
                && state.get("degraded") != Some(&Value::Bool(true))
                && !target.label.is_empty();
        }
        targets.insert(token.into(), target);
    }
    let focused: Vec<_> = entries
        .iter()
        .filter(|e| e.get("focused") == Some(&Value::Bool(true)))
        .collect();
    Read {
        targets,
        focused: if focused.len() == 1 {
            focused[0]
                .get("element_token")
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            None
        },
    }
}
pub fn record(bound: &mut BoundWindow, args: &Value, value: Option<&Value>) {
    if !is_browser(bound) || args.get("include_accessibility_tree") == Some(&Value::Bool(false)) {
        return;
    }
    let Some(state) = value.and_then(Value::as_object) else {
        return;
    };
    let Some(id) = state.get("snapshot_id").and_then(Value::as_str) else {
        return;
    };
    if !state.get("elements").is_some_and(Value::is_array)
        && !state.get("tree_markdown").is_some_and(Value::is_string)
    {
        return;
    }
    bound.browser_surface.retain(|(old, _)| old != id);
    bound.browser_surface.push_back((
        id.into(),
        read(
            state,
            args.get("query").is_none()
                && args.get("since").is_none()
                && args.get("diff_from_snapshot_id").is_none(),
            windows_program(bound).is_some(),
        ),
    ));
    if bound.browser_surface.len() > 4 {
        bound.browser_surface.pop_front();
    }
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reason {
    Unnamed,
    NotAField,
    Unverified,
    Address,
    Web,
}
fn reason(target: Option<&Target>) -> Option<Reason> {
    let Some(t) = target else {
        return Some(Reason::Unverified);
    };
    let role = bare(&t.node.role);
    if role.is_empty() || role == "unknown" {
        return Some(Reason::Unverified);
    }
    if web(&role) || t.ancestors.iter().any(|n| web(&n.role)) {
        return Some(Reason::Web);
    }
    let boundary = t.ancestors.iter().any(native);
    let address = edit_field(&role)
        && ([
            "web_browser_address_and_search_field",
            "urlbar-input",
            "omnibox",
        ]
        .contains(&t.identifier.trim().to_lowercase().as_str())
            || [
                "address and search bar",
                "search or enter address",
                "search or enter website",
                "smart search field",
                "주소 및 검색창",
                "주소창 및 검색창",
                "주소 표시줄 및 검색 창",
            ]
            .iter()
            .any(|s| t.label.trim().to_lowercase().contains(s)));
    if !boundary && address {
        return Some(Reason::Address);
    }
    if boundary || t.complete {
        None
    } else {
        Some(Reason::Unverified)
    }
}
fn refusal(r: Reason) -> AppError {
    let message = match r {
        Reason::Web => {
            "That element is web content in a browser; screen.app() does not drive pages."
        }
        Reason::Address => {
            "That is the browser's address bar; screen.app() does not navigate pages."
        }
        Reason::Unnamed => {
            "Name the element that gets this input. The driver does not report which element of a browser window has the focus."
        }
        Reason::NotAField => {
            "That browser element is not an edit field, so the text could end up in the web page. Name the edit field."
        }
        Reason::Unverified => {
            "GOAT could not tell whether this browser element is part of a web page. Observe a browser dialog again before acting on it."
        }
    };
    let next = match r {
        Reason::Unnamed | Reason::NotAField => NEXT_ELEMENT,
        _ => NEXT,
    };
    AppError::new("browser_surface_required", message, Effect::NotSent).with_next_step(next)
}
/// Group admission in the cell does not supply the other members to the host. Refuse browser
/// groups until the host can inspect all members before any of them is sent.
pub fn group_refusal(bound: &BoundWindow) -> Option<AppError> {
    is_browser(bound).then(|| refusal(Reason::Unverified))
}

/// Skip non-browser windows and unguarded methods. Report specific web, address bar or
/// mixed-target errors first. Without joint preflight, refuse otherwise valid members as
/// `Unverified` because siblings remain unchecked.
pub fn group_refusal_for(
    bound: &BoundWindow,
    method: &str,
    args: &Map<String, Value>,
    resolve: &impl Fn(&Map<String, Value>, &BoundWindow) -> Option<String>,
) -> Option<AppError> {
    if !is_browser(bound) || !guarded(method) {
        return None;
    }
    match guard(bound, method, args, resolve) {
        Err(exact) => Some(exact),
        Ok(()) => Some(refusal(Reason::Unverified)),
    }
}

/// Before dispatch, verify every guarded step targets native chrome, a dialog or sheet. Return
/// the offending index and exact error on failure.
#[allow(clippy::type_complexity)] // Internal batch member tuple slice.
pub fn group_refusal_batch<'a, F>(
    members: &[(
        usize,
        Option<&'a BoundWindow>,
        &'a str,
        &'a Map<String, Value>,
    )],
    resolve: &F,
) -> Option<(usize, AppError)>
where
    F: Fn(usize, &Map<String, Value>, &BoundWindow) -> Option<String>,
{
    for &(idx, bound, method, args) in members {
        let Some(bound) = bound else { continue };
        if !is_browser(bound) || !guarded(method) {
            continue;
        }
        if let Err(err) = guard(bound, method, args, &|el, b| resolve(idx, el, b)) {
            return Some((idx, err));
        }
    }
    None
}
#[allow(clippy::result_large_err)] // AppError is the crate-wide CUA error type.
pub fn guard(
    bound: &BoundWindow,
    method: &str,
    args: &Map<String, Value>,
    resolve: &impl Fn(&Map<String, Value>, &BoundWindow) -> Option<String>,
) -> Result<(), AppError> {
    if !is_browser(bound) || !guarded(method) {
        return Ok(());
    }
    let read = bound.snapshot_id.as_ref().and_then(|id| {
        bound
            .browser_surface
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, r)| r)
    });
    let mut candidates = Vec::new();
    let mut stale = false;
    let windows = windows_program(bound).is_some();
    let mut add = |raw: Option<&Value>| {
        if let Some(el) = raw.and_then(Value::as_object) {
            if let Some(token) = resolve(el, bound) {
                candidates.push(read.and_then(|r| r.targets.get(&token)));
            } else {
                stale = true;
            }
        } else {
            candidates.push(None);
        }
    };
    if method == "drag" && (args.contains_key("fromEnd") || args.contains_key("toEnd")) {
        for key in ["fromEnd", "toEnd"] {
            add(args.get(key).and_then(|v| v.get("elementRef")));
        }
    } else if let Some(el) = args.get("elementRef").filter(|v| v.is_object()) {
        add(Some(el));
    } else if matches!(method, "type_text" | "type_secret" | "press_key") {
        let focused = read.and_then(|r| r.focused.as_ref());
        if windows && read.is_some() && focused.is_none() {
            return Err(refusal(Reason::Unnamed));
        }
        candidates.push(read.and_then(|r| focused.and_then(|t| r.targets.get(t))));
    } else {
        candidates.push(None);
    }
    if stale && candidates.is_empty() {
        return Ok(());
    }
    // The Windows driver posts text to whatever has the focus, which can be the page.
    let types = windows && matches!(method, "type_text" | "type_secret");
    let misses_field = |t: Option<&Target>| {
        let role = bare(&t?.node.role);
        (types && !edit_field(&role)).then_some(Reason::NotAField)
    };
    let judge = |t: Option<&Target>| reason(t).or_else(|| misses_field(t));
    if let Some(r) = candidates.into_iter().filter_map(judge).max() {
        let outdated = read.is_none() && args.get("elementRef").is_some_and(Value::is_object);
        let error = refusal(r);
        return Err(if outdated {
            error.with_next_step(NEXT_READ)
        } else {
            error
        });
    }
    if args.get("elementRef").is_some_and(Value::is_object)
        && (args.get("scrollCenter") == Some(&Value::Bool(true))
            || [
                "x",
                "y",
                "from_x",
                "from_y",
                "to_x",
                "to_y",
                "coordinate_space",
                "window_basis",
                "regionId",
                "fromEnd",
                "toEnd",
            ]
            .iter()
            .any(|key| args.contains_key(*key)))
    {
        return Err(AppError::new(
            "invalid_argument",
            "Pass either an element target or point coordinates, not both.",
            Effect::NotSent,
        ));
    }
    Ok(())
}
