//! Element role/state classification and JSON emission helpers for closed-shadow snapshots.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::direct_cdp::redact::FieldDescriptor;

pub(super) fn build_field_descriptor(
    attrs: &HashMap<String, &str>,
    label_texts: Vec<String>,
    live_val: &str,
    masked_by_css: bool,
) -> FieldDescriptor {
    FieldDescriptor {
        type_: attrs.get("type").map(|s| (*s).to_owned()),
        autocomplete: attrs.get("autocomplete").map(|s| (*s).to_owned()),
        name: attrs.get("name").map(|s| (*s).to_owned()),
        id: attrs.get("id").map(|s| (*s).to_owned()),
        aria_label: attrs.get("aria-label").map(|s| (*s).to_owned()),
        placeholder: attrs.get("placeholder").map(|s| (*s).to_owned()),
        title: attrs.get("title").map(|s| (*s).to_owned()),
        label_texts,
        value: (!live_val.is_empty()).then(|| live_val.to_owned()),
        masked_by_css,
    }
}

pub(super) fn closed_snapshot_states(
    attrs: &HashMap<String, &str>,
    is_checked: bool,
    is_selected: bool,
) -> Vec<&'static str> {
    let mut states = Vec::new();
    if attrs.contains_key("disabled") || attrs.get("aria-disabled").copied() == Some("true") {
        states.push("disabled");
    }
    if is_checked
        || attrs.contains_key("checked")
        || attrs.get("aria-checked").copied() == Some("true")
    {
        states.push("checked");
    }
    if attrs.get("aria-checked").copied() == Some("mixed")
        || attrs.get("aria-pressed").copied() == Some("mixed")
    {
        states.push("mixed");
    }
    match attrs.get("aria-expanded").copied() {
        Some("true") => states.push("expanded"),
        Some("false") => states.push("collapsed"),
        _ => {}
    }
    if attrs.get("aria-pressed").copied() == Some("true") {
        states.push("pressed");
    }
    if is_selected || attrs.get("aria-selected").copied() == Some("true") {
        states.push("selected");
    }
    if attrs.contains_key("readonly") || attrs.get("aria-readonly").copied() == Some("true") {
        states.push("readonly");
    }
    if attrs.contains_key("required") || attrs.get("aria-required").copied() == Some("true") {
        states.push("required");
    }
    if attrs
        .get("aria-invalid")
        .copied()
        .is_some_and(|v| !v.is_empty() && v != "false")
    {
        states.push("invalid");
    }
    if attrs.get("aria-modal").copied() == Some("true") {
        states.push("modal");
    }
    states
}

pub(super) fn infer_element_role(
    tag: &str,
    attrs: &HashMap<String, &str>,
    input_type: &str,
    is_button_input: bool,
    editable: bool,
) -> String {
    let explicit_role = attrs
        .get("role")
        .and_then(|r| r.split_whitespace().next())
        .map(str::to_ascii_lowercase)
        .filter(|role| role != "generic" || !editable);
    explicit_role.unwrap_or_else(|| match tag {
        "BUTTON" => "button".to_owned(),
        "A" if attrs.contains_key("href") => "link".to_owned(),
        "TEXTAREA" => "textbox".to_owned(),
        "SELECT" => "combobox".to_owned(),
        "INPUT" if is_button_input => "button".to_owned(),
        "INPUT" if input_type == "checkbox" => "checkbox".to_owned(),
        "INPUT" if input_type == "radio" => "radio".to_owned(),
        "INPUT" if input_type == "search" => "searchbox".to_owned(),
        "INPUT" if input_type == "number" => "spinbutton".to_owned(),
        "INPUT" if input_type == "range" => "slider".to_owned(),
        "INPUT" if input_type == "file" => "button".to_owned(),
        "INPUT" => "textbox".to_owned(),
        "IMG" => "img".to_owned(),
        "CANVAS" => "canvas".to_owned(),
        "DIALOG" => "dialog".to_owned(),
        t if t.len() == 2 && t.starts_with('H') && matches!(t.as_bytes()[1], b'1'..=b'6') => {
            "heading".to_owned()
        }
        _ if editable => "textbox".to_owned(),
        _ => "generic".to_owned(),
    })
}

pub(super) struct EmitElementContext<'a> {
    pub(super) node: usize,
    pub(super) tag: &'a str,
    pub(super) attrs: &'a HashMap<String, &'a str>,
    pub(super) user_modify: &'a str,
    pub(super) offset_bid: u64,
    pub(super) parent_bid: Option<u64>,
    pub(super) is_field: bool,
    pub(super) field_of: i32,
    pub(super) sensitive: bool,
    pub(super) input_checked: &'a HashSet<usize>,
    pub(super) option_selected: &'a HashSet<usize>,
    pub(super) field_live_value: &'a HashMap<usize, String>,
    pub(super) field_label_texts: &'a HashMap<usize, Vec<String>>,
}

pub(super) fn build_element_entry(ctx: &EmitElementContext<'_>) -> Option<Value> {
    let input_type = ctx
        .attrs
        .get("type")
        .copied()
        .unwrap_or("text")
        .to_ascii_lowercase();
    let editable = ctx
        .attrs
        .get("contenteditable")
        .is_some_and(|&v| v != "false")
        || ctx.user_modify.starts_with("read-write");
    let is_button_input = ctx.tag == "INPUT"
        && matches!(input_type.as_str(), "button" | "submit" | "reset" | "image");
    let role = infer_element_role(
        ctx.tag,
        ctx.attrs,
        input_type.as_str(),
        is_button_input,
        editable,
    );
    let checked = ctx.input_checked.contains(&ctx.node)
        || ctx.attrs.contains_key("checked")
        || ctx.attrs.get("aria-checked").copied() == Some("true");
    let selected = ctx.option_selected.contains(&ctx.node);
    let states = closed_snapshot_states(ctx.attrs, checked, selected);

    if ctx.is_field {
        let val = ctx
            .field_live_value
            .get(&ctx.node)
            .map(String::as_str)
            .unwrap_or("");
        let kind = if editable && ctx.tag != "INPUT" {
            "contenteditable"
        } else if ctx.tag == "TEXTAREA" {
            "textarea"
        } else if ctx.tag == "SELECT" {
            "select"
        } else {
            match input_type.as_str() {
                "text" | "password" | "email" | "number" | "tel" | "url" | "search" | "date"
                | "checkbox" | "radio" | "range" | "file" => input_type.as_str(),
                _ => "other",
            }
        };
        let mut e = json!({
            "frameId": "main",
            "backendNodeId": ctx.offset_bid,
            "parentBackendNodeId": ctx.parent_bid,
            "role": role,
            "field": {
                "kind": kind,
                "filled": if matches!(kind, "checkbox" | "radio") { checked } else { !val.is_empty() },
            }
        });
        if matches!(kind, "checkbox" | "radio") {
            e["field"]["checked"] = json!(checked);
        }
        if ctx.attrs.contains_key("required")
            || ctx.attrs.get("aria-required").copied() == Some("true")
        {
            e["field"]["required"] = json!(true);
        }
        if ctx.sensitive {
            e["sensitive"] = json!(true);
        } else if let Some(label) = ctx
            .attrs
            .get("aria-label")
            .copied()
            .filter(|s| !s.trim().is_empty())
            .map(str::trim)
            .map(str::to_owned)
            .or_else(|| {
                ctx.field_label_texts
                    .get(&ctx.node)
                    .and_then(|v| v.first())
                    .cloned()
            })
            .or_else(|| {
                ctx.attrs
                    .get("placeholder")
                    .or_else(|| ctx.attrs.get("title"))
                    .copied()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.trim().to_owned())
            })
        {
            e["name"] = json!(label);
        }
        if !states.is_empty() {
            e["states"] = json!(states);
        }
        Some(e)
    } else if ctx.field_of == -1 && role != "generic" {
        let mut e = json!({
            "frameId": "main",
            "backendNodeId": ctx.offset_bid,
            "parentBackendNodeId": ctx.parent_bid,
            "role": role,
        });
        if let Some(label) = ctx
            .attrs
            .get("aria-label")
            .or_else(|| ctx.attrs.get("alt"))
            .or_else(|| ctx.attrs.get("value").filter(|_| is_button_input))
            .or_else(|| ctx.attrs.get("title"))
            .copied()
            .filter(|s| !s.trim().is_empty())
        {
            e["name"] = json!(label.trim());
        }
        if ctx.tag == "A"
            && let Some(&href) = ctx.attrs.get("href")
        {
            e["href"] = json!(href);
        }
        if ctx.tag.len() == 2
            && ctx.tag.starts_with('H')
            && let Some(lvl) = ctx.tag.as_bytes()[1].checked_sub(b'0')
            && (1..=6).contains(&lvl)
        {
            e["level"] = json!(lvl);
        }
        if !states.is_empty() {
            e["states"] = json!(states);
        }
        Some(e)
    } else {
        None
    }
}
