//! `app.hover` over goat-cu's window-scoped `move_cursor` (cua-driver 0.73.1-goat.9 and later).
//!
//! A window `move_cursor` never moves the person's pointer. It always moves GOAT's drawn cursor,
//! and where the driver has a pointer-free hover route it also hovers the app and says so in
//! `hover_delivered` / `hover_route`:
//! - macOS: AXShowAlternateUI on the element under the point (`ax_alternate_ui`), an Electron page
//!   through `webContents.sendInputEvent`, or a Chromium page through its browser pointer.
//! - Linux: Hyprland's own Cua input seat (`linux_hyprland_agent_seat`); other desktops answer
//!   `hover_delivered: false`.
//! - Windows: the tool has no window hover route at all (it moves the overlay only and reports no
//!   `hover_delivered`), so the host refuses before dispatch.
//!
//! An overlay-only move is not a hover: agents that trusted one clicked without the hover the task
//! needed (goat-cu `platform-linux/src/tools/move_cursor.rs`). So the cell sees a hover receipt
//! (`hovered: true` and the route) only when the driver delivered one, `hovered: "unknown"` when
//! the driver could not tell, and otherwise a Tier 2 refusal `hover_not_delivered` with nothing
//! sent to the app.

use serde_json::{Map, Value, json};

use crate::screen::app_port::{AppReply, Effect};

/// The refusal code a hover answers when the app saw no hover.
pub(super) const HOVER_NOT_DELIVERED: &str = "hover_not_delivered";

const NEXT_STEP: &str = "Observe the window and act on the hover-only control's element ref \
     (app.observe() lists controls that exist without hover); for a web page use \
     screen.tab().hover().";

/// The most characters of an element's help text (AXHelp) a hover receipt carries.
pub(super) const HELP_TEXT_MAX_CHARS: usize = 512;

/// Whether the pinned driver has any pointer-free hover route on this OS.
pub(super) fn hover_route_exists(os: &str) -> bool {
    matches!(os, "macos" | "linux")
}

/// A Tier 2 refusal for a hover the app did not see: `effectStarted: false`, nothing sent.
pub(super) fn hover_not_delivered_reply(reason: &str, result: Value) -> AppReply {
    AppReply {
        value: json!({
            "category": "refused",
            "result": result,
            "warnings": [],
            "evidence": [],
            "refusal": {
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "unsupported",
                "refusalCode": HOVER_NOT_DELIVERED,
                "recoveryAction": "use_different_tool",
                "reason": reason,
                "nextStep": NEXT_STEP,
            },
        }),
        effect: Effect::NotSent,
        image: None,
    }
}

/// The refusal for an OS where the pinned driver has no hover route (Windows at goat.9).
pub(super) fn hover_unavailable_on_this_os() -> AppReply {
    hover_not_delivered_reply(
        "This computer's driver cannot hover a background app window without moving your \
         pointer, so nothing was sent.",
        Value::Null,
    )
}

/// Maps the input reply of a window `move_cursor` onto the hover receipt or refusal.
pub(super) fn hover_reply(mut reply: AppReply) -> AppReply {
    let Some(body) = reply.value.as_object_mut() else {
        return reply;
    };
    // The driver or host already refused (stale point, missing screenshot, ...): keep it.
    if body.get("category").and_then(Value::as_str) == Some("refused") {
        return reply;
    }
    let result = body
        .get_mut("result")
        .and_then(Value::as_object_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    match result.get("hover_delivered") {
        Some(Value::Bool(true)) => {
            let route = result
                .get("hover_route")
                .and_then(Value::as_str)
                .filter(|r| is_safe_route(r))
                .map(str::to_owned);
            body.insert("result".into(), with_hover(result, json!(true), route));
            reply
        }
        Some(Value::String(s)) if s == "unknown" => {
            body.insert("result".into(), with_hover(result, json!("unknown"), None));
            // The cell's verdict must not read confirmed for a hover nobody could see land.
            body.insert("category".into(), json!("unverifiable"));
            reply.effect = Effect::Unknown;
            reply
        }
        _ => hover_not_delivered_reply(
            "The app saw no hover: only GOAT's drawn cursor moved and your pointer stayed put, \
             so hover-only controls did not appear.",
            Value::Object(result),
        ),
    }
}

fn with_hover(mut result: Map<String, Value>, hovered: Value, route: Option<String>) -> Value {
    // The hovered element's AXHelp text, if the driver read one: app text like an observation's,
    // on one line and bounded, under the one key the cell reads.
    let help = [result.remove("help_text"), result.remove("helpText")]
        .into_iter()
        .flatten()
        .find_map(|value| value.as_str().and_then(help_text));
    if let Some(help) = help {
        result.insert("helpText".into(), json!(help));
    }
    result.insert("hovered".into(), hovered);
    if let Some(route) = route {
        result.insert("hoverRoute".into(), json!(route));
    }
    Value::Object(result)
}

/// One line of at most [HELP_TEXT_MAX_CHARS] characters with control characters and runs of
/// whitespace folded to single spaces; None when nothing readable is left.
fn help_text(raw: &str) -> Option<String> {
    let folded: String = raw
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let bounded: String = folded.chars().take(HELP_TEXT_MAX_CHARS).collect();
    (!bounded.is_empty()).then_some(bounded)
}

/// A route is a short snake_case driver token; anything else never crosses to the cell.
fn is_safe_route(route: &str) -> bool {
    (2..=64).contains(&route.len())
        && route.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && route
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(category: &str, result: Value) -> AppReply {
        AppReply {
            value: json!({"category": category, "result": result, "warnings": [], "evidence": []}),
            effect: if category == "confirmed" {
                Effect::Started
            } else {
                Effect::Unknown
            },
            image: None,
        }
    }

    #[test]
    fn a_delivered_hover_is_a_receipt_with_its_route() {
        let out = hover_reply(input(
            "confirmed",
            json!({"scope": "window", "hover_delivered": true, "hover_route": "ax_alternate_ui", "new_elements": 2}),
        ));
        assert_eq!(out.effect, Effect::Started);
        assert_eq!(out.value["category"], "confirmed");
        assert_eq!(out.value["result"]["hovered"], true);
        assert_eq!(out.value["result"]["hoverRoute"], "ax_alternate_ui");
        assert!(out.value.get("refusal").is_none());
    }

    #[test]
    fn the_element_help_text_reaches_the_cell_as_help_text() {
        for (category, delivered) in [("confirmed", json!(true)), ("confirmed", json!("unknown"))] {
            let out = hover_reply(input(
                category,
                json!({"hover_delivered": delivered, "hover_route": "ax_alternate_ui", "help_text": "  Saves the\ndraft\u{7}  "}),
            ));
            assert_eq!(
                out.value["result"]["helpText"], "Saves the draft",
                "{delivered}"
            );
            assert!(
                out.value["result"].get("help_text").is_none(),
                "{delivered}"
            );
        }
        let out = hover_reply(input(
            "confirmed",
            json!({"hover_delivered": true, "helpText": "x".repeat(2000)}),
        ));
        let help = out.value["result"]["helpText"].as_str().unwrap();
        assert_eq!(help.chars().count(), HELP_TEXT_MAX_CHARS);
        for unusable in [json!(""), json!("\n\t"), json!(42), Value::Null] {
            let out = hover_reply(input(
                "confirmed",
                json!({"hover_delivered": true, "help_text": unusable}),
            ));
            assert!(out.value["result"].get("helpText").is_none(), "{unusable}");
            assert!(out.value["result"].get("help_text").is_none(), "{unusable}");
        }
    }

    #[test]
    fn an_unsafe_route_is_dropped_but_the_hover_stands() {
        let out = hover_reply(input(
            "confirmed",
            json!({"hover_delivered": true, "hover_route": "Secret Window Title"}),
        ));
        assert_eq!(out.value["result"]["hovered"], true);
        assert!(out.value["result"].get("hoverRoute").is_none());
    }

    #[test]
    fn an_overlay_only_move_is_refused_as_not_delivered() {
        for result in [
            json!({"scope": "window", "hover_delivered": false, "effect": "unverifiable"}),
            // Windows-style reply: no hover field at all.
            json!({"scope": "window"}),
            Value::Null,
        ] {
            let out = hover_reply(input("unverifiable", result));
            assert_eq!(out.effect, Effect::NotSent);
            assert_eq!(out.value["category"], "refused");
            let refusal = &out.value["refusal"];
            assert_eq!(refusal["refusalCode"], HOVER_NOT_DELIVERED);
            assert_eq!(refusal["recoverable"], true);
            assert_eq!(refusal["effectStarted"], false);
            assert_eq!(refusal["nothingSent"], true);
            assert!(refusal["reason"].as_str().unwrap().contains("saw no hover"));
        }
    }

    #[test]
    fn an_uncertain_hover_is_unknown_not_refused() {
        let out = hover_reply(input("confirmed", json!({"hover_delivered": "unknown"})));
        assert_eq!(out.effect, Effect::Unknown);
        assert_eq!(out.value["category"], "unverifiable");
        assert_eq!(out.value["result"]["hovered"], "unknown");
        assert!(out.value.get("refusal").is_none());
    }

    #[test]
    fn a_driver_refusal_passes_through_unchanged() {
        let mut refused = input("refused", json!({"code": "screenshot_context_missing"}));
        refused.effect = Effect::NotSent;
        refused.value["refusal"] = json!({"refusalCode": "screenshot_context_missing"});
        let out = hover_reply(refused);
        assert_eq!(
            out.value["refusal"]["refusalCode"],
            "screenshot_context_missing"
        );
    }

    #[test]
    fn only_macos_and_linux_have_a_hover_route_at_goat_9() {
        assert!(hover_route_exists("macos"));
        assert!(hover_route_exists("linux"));
        assert!(!hover_route_exists("windows"));
        let out = hover_unavailable_on_this_os();
        assert_eq!(out.effect, Effect::NotSent);
        assert_eq!(out.value["refusal"]["refusalCode"], HOVER_NOT_DELIVERED);
    }
}
