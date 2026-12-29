//! Which inputs can send a message in a chat app.

use serde_json::{Map, Value};

use super::{GuardElement, bare_role, menu_title, resolve_key_press};
use crate::cua::desktop::panels::PanelScope;
use crate::cua::js::js_trim;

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
