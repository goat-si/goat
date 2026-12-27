//! Which file panel or sheet an element sits in, read from the driver's own element links and
//! identifiers, never from tree text.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::bound::BoundWindow;
use super::guards::{bare_role, chat_app_name, resolve_key_press};

/// The nearest listed sheet or file panel above an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelScope {
    /// No sheet or panel above it.
    None,
    GoToFolder,
    OpenPanel,
    SavePanel,
    OtherSheet,
    /// The chain of parents is broken, so nothing is known.
    Unknown,
}

const MAX_PARENTS: usize = 64;

/// The panel around `entry`, and whether it is part of a web page.
pub(super) fn scope_of(
    entry: &Map<String, Value>,
    by_index: &HashMap<usize, &Map<String, Value>>,
) -> (PanelScope, bool) {
    let text = |e: &Map<String, Value>, key: &str| {
        e.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
    };
    let is_web = |e: &Map<String, Value>| {
        e.get("in_web_content") == Some(&Value::Bool(true))
            || bare_role(&text(e, "role")) == "webarea"
    };
    let mut web = is_web(entry);
    let mut scope = None;
    let mut parent = entry.get("parent_index");
    for _ in 0..MAX_PARENTS {
        let Some(link) = parent else {
            return (scope.unwrap_or(PanelScope::None), web);
        };
        let Some(node) = link
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| by_index.get(&n))
        else {
            return (PanelScope::Unknown, web);
        };
        web |= is_web(node);
        if scope.is_none() {
            scope = match (
                bare_role(&text(node, "role")).as_str(),
                text(node, "identifier").as_str(),
            ) {
                ("sheet", "GoToWindow") => Some(PanelScope::GoToFolder),
                ("sheet" | "window", "open-panel") => Some(PanelScope::OpenPanel),
                ("sheet" | "window", "save-panel") => Some(PanelScope::SavePanel),
                ("sheet", _) => Some(PanelScope::OtherSheet),
                _ => None,
            };
        }
        parent = node.get("parent_index");
    }
    (PanelScope::Unknown, web)
}

/// The path field a bare Return in Go to Folder belongs to, in a chat app with strict input guards.
/// Such a Return only submits the typed folder path and cannot send a message, so it needs no
/// `send: true`. `None` leaves the ordinary chat guard in charge: it is given for anything the
/// window's latest whole read does not prove, and when a person may have used the Mac since.
/// `person_idle` is the seconds since the last hardware key press, click or scroll.
pub fn go_to_folder_return(
    method: &str,
    args: &Map<String, Value>,
    bound: &BoundWindow,
    target: Option<&str>,
    generation: u64,
    person_idle: Option<f64>,
) -> Option<String> {
    if method != "press_key"
        || !bound.strict_input_guards_enabled()
        || chat_app_name(&bound.app_id, bound.bundle_id.as_deref()).is_none()
        || args.contains_key("holdMs")
        || (args.contains_key("elementRef") && target.is_none())
    {
        return None;
    }
    let (key, modifiers) = resolve_key_press(args);
    if key != "enter" || !modifiers.is_empty() {
        return None;
    }
    let read_at = bound.tree_read_at?;
    if bound.connection_generation != generation
        || bound.frames_outdated
        || bound.rows_carried
        || bound.read_partial
        || person_idle.is_none_or(|idle| idle <= read_at.elapsed().as_secs_f64())
    {
        return None;
    }
    let mut fields = bound
        .elements_by_token
        .as_ref()?
        .iter()
        .filter(|(_, e)| e.identifier == "PathTextField");
    let (token, field) = fields.next()?;
    (fields.next().is_none()
        && bare_role(&field.role) == "textfield"
        && !field.in_web_content
        && field.panel == PanelScope::GoToFolder
        && target.is_none_or(|target| target == token))
    .then(|| token.clone())
}
