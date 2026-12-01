//! Port of the observe half of v1 apps/server/src/screenCode/DesktopInputGuards.ts @ 916b5ccc1b2:
//! each observed element's role, labels and table, outline and menu ancestry by driver token
//! (inspectTreeElements), which a read keeps for the input guards. The guards themselves (key
//! resolution, send and paste policy, batch preflight, admitDesktopInput) come with the input
//! slice.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use super::observe_read::DesktopRow;
use super::tree_text::{Listed, parse_tree, titled_indexes};
use crate::cua::js::js_trim;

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
pub(crate) fn bare_role(role: &str) -> String {
    let lower = js_trim(role).to_lowercase();
    lower.strip_prefix("ax").map(str::to_owned).unwrap_or(lower)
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
                identifier,
                raw_label,
                role,
            },
        );
    }
    map
}
