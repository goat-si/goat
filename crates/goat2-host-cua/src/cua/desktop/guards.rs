//! Port of v1 apps/server/src/screenCode/DesktopInputGuards.ts @ 916b5ccc1b2.
//! Observation, key resolution, input admission and batch preflight.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use super::observe_read::DesktopRow;
use super::tree_text::{Listed, parse_tree, titled_indexes};
use crate::cua::js::js_trim;

mod keys;
pub(crate) mod open_file;
pub(crate) mod shortcuts;

pub use keys::resolve_key_press;

/// v1 GuardElement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardElement {
    pub index: Option<usize>,
    pub role: String,
    pub name: String,
    pub raw_label: String,
    /// Label excluding any fallback to the element's current value (title/description only).
    pub non_value_label: String,
    pub description: String,
    pub placeholder: String,
    pub subrole: String,
    pub identifier: String,
    pub editable: bool,
    /// A text field in a list or table that has keyboard focus: the item's name is being edited.
    pub editing_cell: bool,
    pub table_cell: bool,
    pub menu_surface: bool,
    /// The nearest listed sheet or file panel around the element.
    pub panel: super::panels::PanelScope,
    /// The element is part of a web page.
    pub in_web_content: bool,
}

const TABLE_CELL_ROLES: [&str; 3] = ["textfield", "statictext", "cell"];
const TABLE_ANCESTOR_ROLES: [&str; 6] = ["row", "cell", "outline", "outlinerow", "table", "list"];
const MENU_ROLES: [&str; 6] = [
    "menu",
    "menuitem",
    "menubar",
    "menubarextra",
    "menubaritem",
    "statusitem",
];

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn natural(value: Option<&Value>) -> Option<usize> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as usize)
}
pub fn bare_role(role: &str) -> String {
    let lower = js_trim(role).to_lowercase();
    lower.strip_prefix("ax").map(str::to_owned).unwrap_or(lower)
}

/// Agent-facing outcome sentence for refusals, unknown outcomes and human pauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    Refused,
    UnknownOutcome,
    PausedUnsent,
    PausedDispatched,
}

pub fn outcome_sentence(kind: OutcomeKind, app: Option<&str>) -> String {
    let target = app
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("the app");
    match kind {
        OutcomeKind::Refused => "Nothing was sent.".to_owned(),
        OutcomeKind::UnknownOutcome => {
            "It may have taken effect; get the state before retrying, and do not resend.".to_owned()
        }
        OutcomeKind::PausedUnsent => {
            format!("The person worked in {target} and GOAT paused, so nothing was sent.")
        }
        OutcomeKind::PausedDispatched => format!(
            "The person worked in {target} and GOAT paused. It may have taken effect; get the state before retrying, and do not resend."
        ),
    }
}

/// /(?:row|cell|outline|table|list)\b/i: a table role word ending at a JavaScript word boundary.
fn mentions_table_word(markdown: &str) -> bool {
    let lower = markdown.to_ascii_lowercase();
    ["row", "cell", "outline", "table", "list"]
        .iter()
        .any(|word| {
            lower.match_indices(word).any(|(at, _)| {
                let next = lower[at + word.len()..].chars().next();
                !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            })
        })
}

/// Indexes of numbered tree lines indented under a row, cell, outline, table or list line. The
/// driver numbers only actionable or labelled nodes and links parent_index past the rest, so a
/// name field's row can be missing from the element list while its line still holds the field's.
fn table_nested_indexes(markdown: Option<&str>) -> HashSet<usize> {
    let mut nested = HashSet::new();
    // Text without any table role word has no line to nest under, so it is not parsed.
    let Some(markdown) = markdown.filter(|m| mentions_table_word(m)) else {
        return nested;
    };
    let mut open: Vec<(usize, bool)> = Vec::new();
    for line in parse_tree(markdown) {
        while open.last().is_some_and(|(depth, _)| *depth >= line.depth) {
            open.pop();
        }
        if let Some(index) = line.index
            && open.iter().any(|(_, table)| *table)
        {
            nested.insert(index);
        }
        open.push((
            line.depth,
            TABLE_ANCESTOR_ROLES.contains(&bare_role(&line.role).as_str()),
        ));
    }
    nested
}

/// Indexes each observed element's role, labels and table/outline ancestry by driver token.
/// driver_tree is the driver's own tree text, never GOAT's rebuilt one, so a title shown there is
/// real.
pub fn inspect_tree_elements(
    entries: &[Map<String, Value>],
    rows: &[DesktopRow],
    markdown: Option<&str>,
    driver_tree: Option<&str>,
) -> HashMap<String, GuardElement> {
    let nested_in_table = table_nested_indexes(markdown);
    let listed: Vec<Listed> = entries
        .iter()
        .filter_map(|entry| {
            Some(Listed {
                index: natural(entry.get("element_index"))?,
                role: string(entry.get("role")).unwrap_or("").to_owned(),
                label: Some(string(entry.get("label"))?.to_owned()),
                value: None,
            })
        })
        .collect();
    let titled: HashSet<usize> = titled_indexes(driver_tree.unwrap_or(""), &listed)
        .into_iter()
        .collect();
    let mut by_index: HashMap<usize, &Map<String, Value>> = HashMap::new();
    for entry in entries {
        if let Some(index) = natural(entry.get("element_index")) {
            by_index.insert(index, entry);
        }
    }
    let mut row_by_token: HashMap<&str, &DesktopRow> = HashMap::new();
    for row in rows {
        row_by_token.insert(row.driver_token.as_str(), row);
    }
    let role_of = |entry: &Map<String, Value>| bare_role(string(entry.get("role")).unwrap_or(""));
    let mut map = HashMap::new();
    for entry in entries {
        let Some(token) = string(entry.get("element_token")) else {
            continue;
        };
        let role = string(entry.get("role")).unwrap_or("unknown").to_owned();
        let bare = bare_role(&role);
        let editable = entry.get("editable") == Some(&Value::Bool(true))
            || entry.get("settable") == Some(&Value::Bool(true));
        let mut in_table = bare == "cell"
            || natural(entry.get("element_index")).is_some_and(|i| nested_in_table.contains(&i));
        let mut cursor = Some(entry);
        let mut hop = 0;
        while !in_table && hop < 4 {
            let Some(current) = cursor else { break };
            cursor = natural(current.get("parent_index")).and_then(|p| by_index.get(&p).copied());
            if cursor.is_some_and(|c| TABLE_ANCESTOR_ROLES.contains(&role_of(c).as_str())) {
                in_table = true;
            }
            hop += 1;
        }
        let mut in_menu = MENU_ROLES.contains(&bare.as_str());
        let mut menu_cursor = Some(entry);
        let mut hop = 0;
        while !in_menu && hop < 8 {
            let Some(current) = menu_cursor else { break };
            menu_cursor =
                natural(current.get("parent_index")).and_then(|p| by_index.get(&p).copied());
            if menu_cursor.is_some_and(|c| MENU_ROLES.contains(&role_of(c).as_str())) {
                in_menu = true;
            }
            hop += 1;
        }
        let row = row_by_token.get(token).copied();
        let element_index = natural(entry.get("element_index"));
        let index = row.and_then(|r| r.index).or(element_index);
        let raw_label = string(entry.get("label")).unwrap_or("").to_owned();
        let raw_value = entry.get("value").and_then(Value::as_str);
        let raw_value_desc = string(entry.get("value_description"));
        // cua-driver's element_entry falls back label = title ?? description ?? value ??
        // identifier; when label equals value or value_description and no title shows it, the
        // raw label may come from the field's value, so it is left out of search-field identity.
        let explicit_title = string(entry.get("title")).map(str::to_owned).or_else(|| {
            element_index
                .filter(|i| titled.contains(i))
                .map(|_| raw_label.clone())
        });
        let non_value_label = explicit_title.unwrap_or_else(|| {
            if raw_value == Some(raw_label.as_str()) || raw_value_desc == Some(raw_label.as_str()) {
                String::new()
            } else {
                raw_label.clone()
            }
        });
        let identifier = string(entry.get("identifier")).unwrap_or("").to_owned();
        // Settable does not mean editing: the driver can report a list item's name as settable
        // while only the row is selected. Focus on the field is what macOS gives the inline editor.
        let editing_cell = in_table
            && bare == "textfield"
            && entry.get("focused") == Some(&Value::Bool(true))
            && identifier != "PathTextField";
        let (panel, in_web_content) = super::panels::scope_of(entry, &by_index);
        map.insert(
            token.to_owned(),
            GuardElement {
                index,
                name: row.map_or_else(|| raw_label.clone(), |r| r.name.clone()),
                non_value_label,
                description: string(entry.get("description")).unwrap_or("").to_owned(),
                placeholder: string(entry.get("placeholder")).unwrap_or("").to_owned(),
                subrole: string(entry.get("subrole")).unwrap_or("").to_owned(),
                editable,
                editing_cell,
                table_cell: TABLE_CELL_ROLES.contains(&bare.as_str())
                    && in_table
                    && !editing_cell
                    && identifier != "PathTextField",
                menu_surface: in_menu,
                panel,
                in_web_content,
                identifier,
                raw_label,
                role,
            },
        );
    }
    map
}

/// v1 chatAppName: identify applications whose Enter key can send a message.
pub fn chat_app_name(app_id: &str, bundle_id: Option<&str>) -> Option<&'static str> {
    const APPS: [(&str, &str); 7] = [
        ("com.kakao.kakaotalkmac", "KakaoTalk"),
        ("com.tinyspeck.slackmacgap", "Slack"),
        ("com.apple.mobilesms", "Messages"),
        ("com.hnc.discord", "Discord"),
        ("ru.keepcoder.telegram", "Telegram"),
        ("jp.naver.line.mac", "LINE"),
        ("net.whatsapp.whatsapp", "WhatsApp"),
    ];
    let lookup = |id: &str| {
        APPS.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(id))
            .map(|(_, name)| *name)
    };
    bundle_id
        .and_then(lookup)
        .or_else(|| lookup(app_id))
        .or_else(|| {
            APPS.iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(js_trim(app_id)))
                .map(|(_, name)| *name)
        })
}

/// A menu title or label in one canonical spelling: composed characters, and no spaces, control or invisible
/// format characters around it. Accessibility treats a decomposed title as the composed one, so the rules
/// below must see them as one too.
pub fn menu_title(label: &str) -> String {
    use unicode_general_category::{GeneralCategory, get_general_category};
    use unicode_normalization::UnicodeNormalization;
    let composed: String = label.nfc().collect();
    composed
        .trim_matches(|c: char| {
            crate::cua::js::is_js_space(c)
                || c.is_whitespace()
                || c.is_control()
                || get_general_category(c) == GeneralCategory::Format
        })
        .to_owned()
}

pub fn is_paste_label(label: &str) -> bool {
    [
        "paste",
        "paste and match style",
        "paste special…",
        "paste special...",
        "paste style",
        "붙여넣기",
        "스타일 붙여넣기",
    ]
    .contains(&menu_title(label).to_lowercase().as_str())
}

pub fn is_paste_menu_item(element: Option<&GuardElement>) -> bool {
    element.is_some_and(|e| {
        bare_role(&e.role) == "menuitem"
            && (is_paste_label(&e.name) || is_paste_label(&e.raw_label))
    })
}

pub fn is_copy_label(label: &str) -> bool {
    let lower = menu_title(label).to_lowercase();
    ["copy", "cut", "복사", "복사하기", "오려두기", "잘라내기"].contains(&lower.as_str())
        || is_item_copy_label(&lower)
}

/// A text in quotes, as Finder names one selected item: "x", “x” or ‘x’.
fn is_quoted_name(text: &str) -> bool {
    [
        ('"', '"'),
        ('\u{201c}', '\u{201d}'),
        ('\u{2018}', '\u{2019}'),
    ]
    .iter()
    .any(|(open, close)| {
        text.strip_prefix(*open)
            .and_then(|rest| rest.strip_suffix(*close))
            .is_some_and(|name| !name.trim().is_empty())
    })
}

fn is_count(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

/// Finder's Edit menu copy of the selected items (live field retro 20261211.1): "Copy 3 Items",
/// "Copy \"name\"" with straight or curly quotes, and the Korean "“name” 복사하기" or "항목 3개 복사하기"
/// forms. It writes the clipboard exactly like Copy, so it makes the cell the owner; lookalikes
/// such as "Copy Style" or "Copy \"x\" as Pathname" stay out. `lower` is trimmed and lowercased.
fn is_item_copy_label(lower: &str) -> bool {
    if let Some(rest) = lower.strip_prefix("copy ") {
        let rest = rest.trim();
        let counted = rest
            .strip_suffix(" items")
            .or_else(|| rest.strip_suffix(" item"))
            .is_some_and(is_count);
        return counted || is_quoted_name(rest);
    }
    let Some(head) = lower
        .strip_suffix("복사하기")
        .or_else(|| lower.strip_suffix("복사"))
    else {
        return false;
    };
    let head = head.trim();
    is_quoted_name(head)
        || head
            .strip_prefix("항목 ")
            .and_then(|n| n.strip_suffix('개'))
            .is_some_and(is_count)
        || head
            .strip_suffix(" 항목")
            .and_then(|n| n.strip_suffix('개'))
            .is_some_and(is_count)
}

pub fn is_copy_menu_item(element: Option<&GuardElement>) -> bool {
    element.is_some_and(|e| {
        bare_role(&e.role) == "menuitem" && (is_copy_label(&e.name) || is_copy_label(&e.raw_label))
    })
}

/// A copy or cut the cell sends: exactly cmd+c/x, ctrl+c/x, ctrl+shift+c/x, ctrl+insert or
/// shift+delete, a click (or Enter/Space) on the Copy or Cut menu item, or an invoke_menu path
/// ending in Copy or Cut. Its clipboard write is what makes the cell the clipboard's owner (see
/// clipboard_owner), so other chords never count.
pub fn is_copy_action(
    method: &str,
    args: &Map<String, Value>,
    element: Option<&GuardElement>,
) -> bool {
    if method == "click" && is_copy_menu_item(element) {
        return true;
    }
    if method == "press_key" || method == "hotkey" {
        let (key, modifiers) = resolve_key_press(args);
        let exactly = |set: &[&str]| {
            modifiers.len() == set.len() && set.iter().all(|m| modifiers.contains(*m))
        };
        if is_copy_menu_item(element)
            && exactly(&[])
            && matches!(key.as_str(), "enter" | "return" | "space")
        {
            return true;
        }
        if ((key == "c" || key == "x")
            && (exactly(&["cmd"]) || exactly(&["ctrl"]) || exactly(&["ctrl", "shift"])))
            || (key == "insert" && exactly(&["ctrl"]))
            || ((key == "delete" || key == "forward_delete") && exactly(&["shift"]))
        {
            return true;
        }
    }
    method == "invoke_menu"
        && args
            .get("path")
            .and_then(Value::as_array)
            .and_then(|path| path.last())
            .and_then(Value::as_str)
            .is_some_and(is_copy_label)
}

/// The refusal every paste gets unless the cell owns the clipboard.
pub fn clipboard_paste_refusal() -> crate::cua::screen_error::ScreenRunError {
    const PASTE_MSG: &str = "Paste would insert the person's clipboard. Insert text with type(text, N); it restores the clipboard.";
    let mut error = crate::cua::screen_error::fail("permission_denied", PASTE_MSG);
    error.detail = Some("clipboard_paste_blocked".to_owned());
    error.public_message = Some(PASTE_MSG);
    error
}

/// v1 paste checks, in admission order; callers apply these only in strict mode.
pub fn is_paste_action(
    method: &str,
    args: &Map<String, Value>,
    element: Option<&GuardElement>,
    endpoints: Option<&[DragEndpointGuard<'_>]>,
) -> bool {
    if is_paste_menu_item(element)
        || endpoints.is_some_and(|ends| ends.iter().any(|e| is_paste_menu_item(e.element)))
    {
        return true;
    }
    if method == "press_key" || method == "hotkey" {
        let (key, modifiers) = resolve_key_press(args);
        // Guard macOS (`cmd+v`) AND Windows/Linux (`ctrl+v`, `shift+insert`) paste chords (WL-406).
        if (key == "v" && (modifiers.contains("cmd") || modifiers.contains("ctrl")))
            || (key == "insert" && modifiers.contains("shift"))
        {
            return true;
        }
    }
    method == "invoke_menu"
        && args
            .get("path")
            .and_then(Value::as_array)
            .and_then(|path| path.last())
            .and_then(Value::as_str)
            .is_some_and(is_paste_label)
}

fn is_search_field(element: Option<&GuardElement>) -> bool {
    let Some(e) = element else { return false };
    let role = bare_role(&e.role);
    if role == "searchfield" || bare_role(&e.subrole) == "searchfield" {
        return true;
    }
    if role != "textfield" {
        return false;
    }
    let combined = format!(
        "{} {} {} {}",
        e.non_value_label, e.description, e.placeholder, e.identifier
    )
    .to_lowercase();
    ["search", "검색", "찾기"]
        .iter()
        .any(|hint| combined.contains(hint))
}

fn is_send_button(element: Option<&GuardElement>) -> bool {
    let Some(e) = element else { return false };
    if bare_role(&e.role) != "button" {
        return false;
    }
    let labels: Vec<_> = [&e.name, &e.raw_label, &e.description]
        .into_iter()
        .map(|s| js_trim(s))
        .filter(|s| !s.is_empty())
        .collect();
    if labels.is_empty() {
        return true;
    }
    let combined = format!("{} {}", labels.join(" "), e.identifier).to_lowercase();
    ["send", "보내기", "전송", "submit"]
        .iter()
        .any(|hint| combined.contains(hint))
}

/// Whether this input confirms an Open panel, which in a chat app hands the chosen file to the
/// conversation: its confirm button, or the open action of a file in it. A sheet the driver could
/// not read is missing from its list, so the button counts everywhere but in a proven Save panel.
fn confirms_open_panel(
    method: &str,
    args: &Map<String, Value>,
    element: Option<&GuardElement>,
) -> bool {
    use super::panels::PanelScope;
    let Some(e) = element else { return false };
    if e.identifier == "OKButton" && bare_role(&e.role) == "button" {
        return e.panel != PanelScope::SavePanel;
    }
    method == "click"
        && args
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|action| matches!(bare_role(action).as_str(), "open" | "confirm"))
        && matches!(
            e.panel,
            PanelScope::OpenPanel | PanelScope::OtherSheet | PanelScope::Unknown
        )
}

#[derive(Debug, PartialEq, Eq)]
pub enum SendPolicy {
    Allow,
    RefuseUnaddressed,
    RefuseSend,
    RefusePoint,
}

pub fn send_policy(
    method: &str,
    args: &Map<String, Value>,
    element_token: Option<&str>,
    element: Option<&GuardElement>,
    aimed: bool,
) -> SendPolicy {
    let send = args.get("send") == Some(&Value::Bool(true));
    if (method == "click" || method == "right_click") && element_token.is_none() && aimed {
        return SendPolicy::RefusePoint;
    }
    if method == "drag" {
        return SendPolicy::RefusePoint;
    }
    let key = (method == "press_key" || method == "hotkey").then(|| resolve_key_press(args).0);
    let enter = key.as_deref() == Some("enter");
    let button_key = enter || matches!(key.as_deref(), Some("space" | " "));
    if element_token.is_none() && (method == "type_text" || enter) {
        return SendPolicy::RefuseUnaddressed;
    }
    let decision = || {
        if send {
            SendPolicy::Allow
        } else {
            SendPolicy::RefuseSend
        }
    };
    if (is_send_button(element) || confirms_open_panel(method, args, element))
        && (method == "click"
            || method == "right_click"
            || ((method == "press_key" || method == "hotkey") && button_key))
    {
        return decision();
    }
    if method == "press_key" && element_token.is_some() && enter && !is_search_field(element) {
        return decision();
    }
    if method == "type_text"
        && element_token.is_some()
        && args
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|s| s.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}'))
    {
        return decision();
    }
    if method == "invoke_menu"
        && args
            .get("path")
            .and_then(Value::as_array)
            .and_then(|p| p.last())
            .and_then(Value::as_str)
            .is_some_and(|s| {
                let s = menu_title(s).to_lowercase();
                ["send", "보내기", "전송", "submit"]
                    .iter()
                    .any(|hint| s.contains(hint))
            })
    {
        return decision();
    }
    SendPolicy::Allow
}

#[derive(Debug, Clone)]
pub struct DragEndpointGuard<'a> {
    pub element_token: Option<String>,
    pub element: Option<&'a GuardElement>,
    pub placed: Option<super::frames::Placed>,
    pub aimed: bool,
}

pub struct GuardBound<'a> {
    pub app_id: &'a str,
    pub bundle_id: Option<&'a str>,
    pub elements_by_token: Option<&'a HashMap<String, GuardElement>>,
    /// The bound window's element frames, in v1's Map insertion order.
    pub frames: Option<&'a super::frames::ElementFrames>,
    pub frames_basis: Option<super::frames::Rect>,
    pub window_bounds: Option<super::frames::Rect>,
    pub last_clicked_table_cell: Option<&'a Value>,
    pub strict_input_guards: Option<bool>,
    /// True when the cell owns the clipboard (`clipboard_owner::CellClipboard::grants_paste`).
    pub clipboard_owned_by_cell: bool,
}

pub struct GuardInput<'a> {
    pub method: &'a str,
    pub args: &'a Map<String, Value>,
    pub app_id: &'a str,
    pub bundle_id: Option<&'a str>,
    pub element_token: Option<&'a str>,
    pub element: Option<&'a GuardElement>,
    pub placed: Option<super::frames::Placed>,
    pub window_bounds: Option<super::frames::Rect>,
    pub last_clicked_table_cell: Option<&'a Value>,
    pub drag_endpoints: Option<Vec<DragEndpointGuard<'a>>>,
    pub strict: Option<bool>,
    /// A paste is admitted only when this cell's own copy wrote the clipboard and nothing else
    /// has written it since; everything else keeps `clipboard_paste_blocked`.
    pub clipboard_owned_by_cell: bool,
}

/// Error codes match the v1 drag endpoint resolver.
#[derive(Debug, PartialEq, Eq)]
pub enum GuardInputError {
    InvalidArgument,
    StaleReference,
}

pub fn build_guard_input<'a>(
    method: &'a str,
    args: &'a Map<String, Value>,
    bound: &'a GuardBound<'a>,
    element_token: Option<&'a str>,
    resolve_token: impl Fn(&Map<String, Value>) -> Option<String>,
) -> Result<GuardInput<'a>, GuardInputError> {
    let mut endpoints = None;
    if method == "drag" && (args.contains_key("fromEnd") || args.contains_key("toEnd")) {
        let mut resolved = Vec::new();
        for raw in [args.get("fromEnd"), args.get("toEnd")] {
            let end = raw
                .and_then(Value::as_object)
                .ok_or(GuardInputError::InvalidArgument)?;
            if let Some(el) = end.get("elementRef").and_then(Value::as_object) {
                let token = resolve_token(el)
                    .filter(|s| !s.is_empty())
                    .ok_or(GuardInputError::StaleReference)?;
                let element = bound.elements_by_token.and_then(|m| m.get(&token));
                let placed = bound.frames.and_then(|m| m.get(&token)).copied();
                resolved.push(DragEndpointGuard {
                    element_token: Some(token.clone()),
                    element,
                    placed,
                    aimed: false,
                });
                if let (Some(placed), Some(frames), Some(elements)) =
                    (placed, bound.frames, bound.elements_by_token)
                {
                    let cx = placed.frame.x + placed.frame.w / 2.0;
                    let cy = placed.frame.y + placed.frame.h / 2.0;
                    for (other_token, other_placed) in frames.iter() {
                        let f = other_placed.frame;
                        if other_token != token
                            && f.w > 0.0
                            && f.h > 0.0
                            && cx >= f.x
                            && cx <= f.x + f.w
                            && cy >= f.y
                            && cy <= f.y + f.h
                            && let Some(other) = elements.get(other_token)
                        {
                            resolved.push(DragEndpointGuard {
                                element_token: Some(other_token.to_owned()),
                                element: Some(other),
                                placed: Some(*other_placed),
                                aimed: false,
                            });
                        }
                    }
                }
            } else {
                resolved.push(DragEndpointGuard {
                    element_token: None,
                    element: None,
                    placed: None,
                    aimed: end.contains_key("x") || end.contains_key("y"),
                });
            }
        }
        endpoints = Some(resolved);
    }
    Ok(GuardInput {
        method,
        args,
        app_id: bound.app_id,
        bundle_id: bound.bundle_id,
        element_token,
        element: element_token.and_then(|t| bound.elements_by_token.and_then(|m| m.get(t))),
        placed: element_token
            .and_then(|t| bound.frames.and_then(|m| m.get(t)))
            .copied(),
        window_bounds: bound.frames_basis.or(bound.window_bounds),
        last_clicked_table_cell: bound.last_clicked_table_cell,
        drag_endpoints: endpoints,
        strict: bound.strict_input_guards,
        clipboard_owned_by_cell: bound.clipboard_owned_by_cell,
    })
}

/// v1 DesktopInputGuards.ts: visible bounds permit menu popups outside the window.
pub fn has_visible_click_bounds(
    placed: Option<super::frames::Placed>,
    window: Option<super::frames::Rect>,
    element: Option<&GuardElement>,
) -> bool {
    let Some(p) = placed else { return true };
    let f = p.frame;
    if f.w <= 0.0 || f.h <= 0.0 {
        return false;
    }
    if element.is_some_and(|e| e.menu_surface) {
        return true;
    }
    let Some(w) = p.window.or(window) else {
        return true;
    };
    let touches = |w: super::frames::Rect| {
        w.w <= 0.0
            || w.h <= 0.0
            || (f.x + f.w > w.x && f.x < w.x + w.w && f.y + f.h > w.y && f.y < w.y + w.h)
    };
    touches(w) || p.sheet.is_some_and(touches)
}

#[derive(Debug, Clone, Default)]
pub struct Admission {
    pub refused: Option<crate::cua::screen_error::ScreenRunError>,
    pub clicked_table_cell: Option<Value>,
    pub clear_clicked_table_cell: bool,
    /// The admitted input copies or cuts: the dispatch settles clipboard ownership for the cell.
    pub copies_clipboard: bool,
    /// The admitted input pastes on the cell's clipboard ownership: the dispatch checks the
    /// clipboard again right before sending it.
    pub pastes_cell_clipboard: bool,
}

pub fn admit_desktop_input(input: &GuardInput<'_>) -> Admission {
    let mut admission = admit_desktop_input_checks(input);
    if admission.refused.is_none() {
        admission.copies_clipboard = is_copy_action(input.method, input.args, input.element);
        admission.pastes_cell_clipboard = input.strict == Some(true)
            && input.clipboard_owned_by_cell
            && (is_paste_menu_item(input.element)
                || is_paste_action(input.method, input.args, None, None));
    }
    admission
}

fn admit_desktop_input_checks(input: &GuardInput<'_>) -> Admission {
    use crate::cua::screen_error::fail;
    let refuse = |code, detail: &'static str, public_message: &'static str, message: String| {
        let mut error = fail(code, message);
        error.detail = Some(detail.to_owned());
        error.public_message = Some(public_message);
        Admission {
            refused: Some(error),
            ..Admission::default()
        }
    };
    let m = input.method;
    let a = input.args;
    let e = input.element;
    let token = input.element_token;
    let guard = input.strict == Some(true);
    if let Some(error) = shortcuts::refusal(m, a, input.bundle_id) {
        return Admission {
            refused: Some(error),
            ..Admission::default()
        };
    }
    if m == "open_file"
        && let Some(error) = open_file::admission(a, input.bundle_id)
    {
        return Admission {
            refused: Some(error),
            ..Admission::default()
        };
    }
    if m == "type_text" && a.get("replace") == Some(&Value::Bool(true)) {
        const MSG: &str = "Use setValue(target, text) to replace a field's whole value; type() inserts at the cursor.";
        return refuse("unsupported", "type_replace_unsupported", MSG, MSG.into());
    }
    let paste_refused = || Admission {
        refused: Some(clipboard_paste_refusal()),
        ..Admission::default()
    };
    // A drag onto a Paste menu item is never a cell-owned paste.
    if guard
        && ((is_paste_menu_item(e) && !input.clipboard_owned_by_cell)
            || input
                .drag_endpoints
                .as_ref()
                .is_some_and(|ends| ends.iter().any(|end| is_paste_menu_item(end.element))))
    {
        return paste_refused();
    }
    let bounds_error = |label: String| {
        format!(
            "Element {label} has no visible click bounds; scroll it into view (scroll({label})) or observe again."
        )
    };
    const BOUNDS_PUBLIC: &str =
        "Target element has no visible click bounds; scroll it into view or observe again.";
    if guard && let Some(ends) = &input.drag_endpoints {
        for end in ends {
            if let Some(t) = &end.element_token
                && !has_visible_click_bounds(end.placed, input.window_bounds, end.element)
            {
                return refuse(
                    "invalid_argument",
                    "no_visible_click_bounds",
                    BOUNDS_PUBLIC,
                    bounds_error(
                        end.element
                            .and_then(|e| e.index)
                            .map_or_else(|| t.clone(), |i| i.to_string()),
                    ),
                );
            }
        }
    }
    if guard && !input.clipboard_owned_by_cell && is_paste_action(m, a, None, None) {
        return paste_refused();
    }
    if guard
        && matches!(m, "click" | "right_click")
        && let Some(t) = token
        && !has_visible_click_bounds(input.placed, input.window_bounds, e)
    {
        return refuse(
            "invalid_argument",
            "no_visible_click_bounds",
            BOUNDS_PUBLIC,
            bounds_error(
                e.and_then(|e| e.index)
                    .map_or_else(|| t.to_owned(), |i| i.to_string()),
            ),
        );
    }
    let addressed = e.filter(|e| e.table_cell).and_then(|e| {
        e.index
            .map(|i| Value::from(i as u64))
            .or_else(|| token.map(Value::from))
    });
    let clicked = if token.is_none() {
        input.last_clicked_table_cell.cloned()
    } else {
        None
    };
    let key = matches!(m, "press_key" | "hotkey").then(|| resolve_key_press(a));
    let edits = key.as_ref().is_some_and(|(k, mods)| {
        matches!(k.as_str(), "backspace" | "delete" | "forward_delete")
            || (!mods.contains("cmd")
                && !mods.contains("ctrl")
                && (k == "tab" || (k.chars().count() == 1 && k != " ")))
    });
    let cell = if m == "type_text" || edits {
        addressed.as_ref().or(clicked.as_ref())
    } else if m == "set_value" {
        addressed.as_ref()
    } else {
        None
    };
    if guard && let Some(cell) = cell {
        let label = cell
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| cell.to_string());
        return refuse(
            "invalid_argument",
            "table_cell_not_editing",
            "Target is a name cell in a list or table that is not being edited; press Enter on it to start editing, observe() again, then type into the focused cell.",
            format!(
                "Element {label} is a name cell in a list or table that is not being edited, so typing or setValue would go to the list or rename the file. Press Enter on it to start editing, observe() again and type into the focused cell by its number; to go to a folder, open Go to Folder (cmd+shift+g) and set its PathTextField."
            ),
        );
    }
    if guard && let Some(chat) = chat_app_name(input.app_id, input.bundle_id) {
        let point = a.get("point").and_then(Value::as_object);
        let aimed = ["x", "y", "from_x", "from_y", "to_x", "to_y"]
            .iter()
            .any(|k| a.contains_key(*k) || point.is_some_and(|p| p.contains_key(*k)));
        match send_policy(m, a, token, e, aimed) {
            SendPolicy::Allow => (),
            SendPolicy::RefusePoint => {
                return refuse(
                    "invalid_argument",
                    "chat_point_refused",
                    if m == "drag" {
                        "Drag is unavailable in chat apps because a pointer gesture cannot be checked for a send button; click or scroll an observed element by number instead."
                    } else {
                        "Use observed element numbers in chat apps; pointer coordinates cannot be checked for a send button."
                    },
                    if m == "drag" {
                        format!(
                            "Drag is unavailable in {chat} because a pointer gesture cannot be checked for a send button; click or scroll an element by number instead."
                        )
                    } else {
                        format!(
                            "Use element numbers in {chat}; a point cannot be checked for a send button."
                        )
                    },
                );
            }
            SendPolicy::RefuseUnaddressed => {
                return refuse(
                    "invalid_argument",
                    "chat_unaddressed_refused",
                    "In chat apps, keys without a target go to whatever has focus, often the message field. Pass an observed target element.",
                    format!(
                        "In {chat}, keys without a target go to whatever has focus, often the message field. Name the field."
                    ),
                );
            }
            SendPolicy::RefuseSend => {
                return refuse(
                    "permission_denied",
                    "chat_send_requires_flag",
                    "This action can send a message in a chat app. Call it again with { send: true } if the person asked you to send it.",
                    format!(
                        "This can send a message in {chat}. If the person asked you to send it, call it again with {{ send: true }}; otherwise leave the text in the field and tell them it is ready."
                    ),
                );
            }
        }
    }
    if matches!(m, "click" | "right_click") && e.is_some_and(|e| e.table_cell) {
        return Admission {
            clicked_table_cell: Some(addressed.unwrap_or(Value::from(0))),
            ..Admission::default()
        };
    }
    if key
        .as_ref()
        .is_some_and(|(k, mods)| k == "enter" && mods.is_empty())
        && addressed.as_ref().or(clicked.as_ref()).is_some()
    {
        return Admission {
            clear_clicked_table_cell: true,
            ..Admission::default()
        };
    }
    if token.is_some()
        && !e.is_some_and(|e| e.table_cell)
        && matches!(
            m,
            "click" | "right_click" | "press_key" | "type_text" | "set_value"
        )
    {
        return Admission {
            clear_clicked_table_cell: true,
            ..Admission::default()
        };
    }
    Admission::default()
}

pub const BATCH_FAILED_CATEGORIES: [&str; 3] = ["partial", "suspected_noop", "refused"];

/// Preflight all calls before dispatch, retaining a simulated clicked cell.
pub fn preflight_desktop_batch<'a, T>(
    calls: &'a [T],
    mut inspect: impl FnMut(
        &'a T,
    ) -> Result<
        (u64, GuardInput<'a>),
        Box<crate::cua::screen_error::ScreenRunError>,
    >,
    call_id: impl Fn(&T) -> u64,
) -> Option<Vec<(u64, crate::cua::screen_error::ScreenRunError)>> {
    let mut simulated: Option<Value> = None;
    let mut initialized = false;
    for (index, call) in calls.iter().enumerate() {
        let result = inspect(call).and_then(|(_, input)| {
            if !initialized {
                simulated = input.last_clicked_table_cell.cloned();
                initialized = true;
            }
            let local = GuardInput {
                last_clicked_table_cell: simulated.as_ref(),
                ..input
            };
            let admission = admit_desktop_input(&local);
            if let Some(error) = admission.refused {
                return Err(Box::new(error));
            }
            if let Some(cell) = admission.clicked_table_cell {
                simulated = Some(cell);
            }
            Ok(())
        });
        if let Err(error) = result {
            let halted = call_id(call);
            return Some(calls.iter().enumerate().map(|(i, c)| (call_id(c), if i == index { (*error).clone() } else { crate::cua::screen_error::fail("not_run", format!("Call {halted} in this cell failed, so this call did not run. Observe in a new cell before acting again.")) })).collect());
        }
    }
    None
}

#[cfg(test)]
mod outcome_tests;

#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod shortcut_shim_tests;
