//! app.menu on macOS: the helper presses the item while the menus stay closed (AXClosedMenu.swift), and the
//! driver's own menu route runs only when the helper pressed nothing. send_input_raw calls this after every
//! check it makes for driver input, so both routes stay behind the same gates.

use super::*;
use crate::cua::helper::{HelperServiceManager, ServiceCallError};
use tokio::time::Instant;

const TOOL: &str = "invoke_menu";
const METHOD: &str = "pressClosedMenuItem";
/// Helper feature that offers the call.
const FEATURE: &str = "closedMenuPress";
/// What the helper may use to find the item. One slow Accessibility request and the press can come on top.
const HELPER_BUDGET: Duration = Duration::from_secs(2);
const RPC_LIMIT: Duration = Duration::from_secs(6);
/// How long another request may keep the helper busy before the driver's route is used instead.
const LOCK_WAIT: Duration = Duration::from_secs(2);
const MIN_REMAINING: Duration = Duration::from_secs(8);
const DISABLED: &str = "The menu item is disabled right now; the command did not run.";

/// Asks the helper to press. Tests answer in its place.
#[async_trait]
pub(super) trait ClosedMenuRpc: Send + Sync {
    /// The helper that offers the press, by bundle id.
    fn helper(&self, driver: &CuaDriver) -> Option<String>;
    /// may_send runs once nothing else can delay the request; false sends nothing.
    async fn press(
        &self,
        helper: &str,
        params: Value,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, ServiceCallError>;
}

pub(super) struct HelperClosedMenu;

#[async_trait]
impl ClosedMenuRpc for HelperClosedMenu {
    fn helper(&self, driver: &CuaDriver) -> Option<String> {
        driver
            .helper()
            .filter(|h| h.features.iter().any(|f| f == FEATURE))
            .map(|h| h.bundle_id.clone())
    }

    async fn press(
        &self,
        helper: &str,
        params: Value,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, ServiceCallError> {
        HelperServiceManager::global()
            .call_active_service_rpc_checked(helper, METHOD, params, RPC_LIMIT, LOCK_WAIT, may_send)
            .await
    }
}

/// How the helper's try ended.
#[derive(Debug, PartialEq)]
pub(super) enum ClosedMenu {
    /// This is the reply, in the driver's form. The driver must not run.
    Answered(Value),
    /// Nothing was pressed, so the driver may run. disabled: the item read as disabled while the app was
    /// behind another one, where macOS disables some items until their menu is validated.
    Driver { disabled: bool },
}

const HAND_OVER: ClosedMenu = ClosedMenu::Driver { disabled: false };

fn read_answer(answer: Result<Value, ServiceCallError>) -> ClosedMenu {
    let answer = match answer {
        Ok(answer) => answer,
        Err(ServiceCallError::NotSent(_)) => return HAND_OVER,
        // The helper raises these before it looks at a menu.
        Err(ServiceCallError::Refused { code, .. })
            if matches!(
                code.as_str(),
                "bad_request" | "app_not_approved" | "app_excluded" | "unknown_method"
            ) =>
        {
            return HAND_OVER;
        }
        Err(_) => return ClosedMenu::Answered(no_answer()),
    };
    let acted = answer.get("acted") != Some(&Value::Bool(false));
    let active = answer.get("appActive") == Some(&Value::Bool(true));
    match (answer.get("status").and_then(Value::as_str), acted) {
        (Some("pressed"), true) => ClosedMenu::Answered(sent(
            "Pressed the closed menu item without opening a menu or activating the app; verify the command's effect from fresh state.",
        )),
        (Some("unverifiable"), true) => ClosedMenu::Answered(sent(
            "The closed menu item was pressed, but the app did not say whether it ran the command. Read the window before invoking it again.",
        )),
        (Some("disabled"), false) if active => ClosedMenu::Answered(disabled_refusal()),
        (Some("disabled"), false) => ClosedMenu::Driver { disabled: true },
        (Some("handoff"), false) => HAND_OVER,
        _ => ClosedMenu::Answered(no_answer()),
    }
}

/// The driver's own answer to a menu command it ran in the background. An accepted press does not prove what
/// the command did.
fn sent(summary: &str) -> Value {
    json!({
        "status": "settled",
        "result": {
            "isError": false,
            "content": [{"type": "text", "text": summary}],
            "structuredContent": {
                "effect": "unverifiable",
                "route": "accessibility",
                "delivery": {"mode": "background"},
                "summary": summary,
            },
        },
    })
}

/// The press may have landed. Neither timedOut nor transportLost is set: they are about the driver.
fn no_answer() -> Value {
    json!({
        "status": "unknown_outcome",
        "error": {
            "code": -32000,
            "message": "The computer use helper did not say whether it pressed the menu item.",
        },
    })
}

fn disabled_refusal() -> Value {
    json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": DISABLED}],
            "structuredContent": {
                "code": "menu_item_disabled",
                "dispatched": false,
                "effect": "refused",
                "status": "refused",
                "refusal": {"code": "menu_item_disabled", "message": DISABLED},
            },
        },
    })
}

/// The driver's reply after the helper read the item as disabled. The driver validates the menu first, so its
/// refusal after that validation settles the matter; its own words would send the agent to the foreground.
pub(super) fn name_disabled_item(envelope: Value) -> Value {
    let said = driver_value(&envelope);
    let field = |name: &str| said.and_then(|v| v.get(name));
    // A disabled Save goes through macOS Automation, which can wait for the person: the driver layer types
    // that refusal, and it must stay the hard stop it is.
    let typed = ["refused", "detail"]
        .iter()
        .any(|name| field(name).is_some());
    let agrees = !typed
        && driver_refusal_code(&envelope) == Some("background_unavailable")
        && field("dispatch").and_then(Value::as_str) == Some("validation_posted")
        && field("dispatched") == Some(&Value::Bool(false))
        && !driver_outcome_safety(Some(TOOL), &envelope, None).possible_commit;
    if agrees { disabled_refusal() } else { envelope }
}

impl CuaAppEngine {
    /// Tries the helper's press for one admitted menu call.
    pub(super) async fn press_closed_menu(
        &self,
        driver: &CuaDriver,
        bundle_id: Option<&str>,
        forwarded: &Value,
        until: Instant,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> ClosedMenu {
        // The driver checks these inside its call. When one fails, it is the driver that says so.
        if !driver.mcp_flags().allows_tool(TOOL, forwarded) || !driver.manifest_allows_tool(TOOL) {
            return HAND_OVER;
        }
        let Some(helper) = self.closed_menu.helper(driver) else {
            return HAND_OVER;
        };
        // Without a window nothing shows whose document the command would act on.
        let (Some(app), Some(pid), Some(window)) = (
            bundle_id,
            forwarded.get("pid"),
            forwarded.get("window_id").filter(|w| w.as_u64() > Some(0)),
        ) else {
            return HAND_OVER;
        };
        if until.saturating_duration_since(Instant::now()) < MIN_REMAINING {
            return HAND_OVER;
        }
        let path: Vec<String> = forwarded
            .get("path")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(crate::cua::desktop::guards::menu_title)
            .collect();
        let params = json!({
            "pid": pid,
            "windowId": window,
            "apps": [app],
            "path": path,
            "budgetMs": HELPER_BUDGET.as_millis() as u64,
        });
        read_answer(self.closed_menu.press(&helper, params, may_send).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answered(value: Value) -> ClosedMenu {
        read_answer(Ok(value))
    }

    #[test]
    fn only_an_answer_that_pressed_nothing_reaches_the_driver() {
        let say = |status: &str, acted: bool, active: bool| {
            answered(json!({"status": status, "acted": acted, "appActive": active}))
        };
        for acted in ["pressed", "unverifiable"] {
            let ClosedMenu::Answered(reply) = say(acted, true, false) else {
                panic!("{acted} must not run the driver too");
            };
            assert_eq!(
                reply["result"]["structuredContent"]["effect"],
                "unverifiable"
            );
        }
        assert_eq!(say("handoff", false, false), HAND_OVER);
        assert_eq!(
            say("disabled", false, false),
            ClosedMenu::Driver { disabled: true }
        );
        assert_eq!(
            say("disabled", false, true),
            ClosedMenu::Answered(disabled_refusal())
        );
        for unclear in [
            json!({}),
            json!({"status": "handoff"}),
            json!({"status": "handoff", "acted": true}),
            json!({"status": "pressed", "acted": false}),
        ] {
            assert_eq!(answered(unclear), ClosedMenu::Answered(no_answer()));
        }
    }

    #[test]
    fn a_helper_error_counts_as_untouched_only_when_it_comes_before_any_menu() {
        let refused = |code: &str| {
            read_answer(Err(ServiceCallError::Refused {
                code: code.into(),
                message: String::new(),
            }))
        };
        assert_eq!(refused("app_not_approved"), HAND_OVER);
        assert_eq!(refused("unknown_method"), HAND_OVER);
        assert_eq!(refused("internal"), ClosedMenu::Answered(no_answer()));
        assert_eq!(
            read_answer(Err(ServiceCallError::NotSent("busy".into()))),
            HAND_OVER
        );
        assert_eq!(
            read_answer(Err(ServiceCallError::NoAnswer("timed out".into()))),
            ClosedMenu::Answered(no_answer())
        );
    }

    /// The pinned driver's reply for an item that stays disabled after it validated the menu.
    fn driver_disabled() -> Value {
        json!({"status": "settled", "result": {"isError": true, "content": [], "structuredContent": {
            "code": "background_unavailable", "dispatch": "validation_posted", "dispatched": false,
            "effect": "refused", "keys_sent": true, "status": "refused",
            "next_call": {"tool": "get_window_state", "arguments": {"pid": 42, "window_id": 7}},
            "refusal": {"code": "background_unavailable", "message": "call bring_to_front"},
        }}})
    }

    #[test]
    fn the_driver_must_have_validated_the_menu_to_settle_that_an_item_is_disabled() {
        assert_eq!(name_disabled_item(driver_disabled()), disabled_refusal());
        let changed = |key: &str, value: Value| {
            let mut reply = driver_disabled();
            reply["result"]["structuredContent"][key] = value;
            reply
        };
        let mut other_code = driver_disabled();
        other_code["result"]["structuredContent"]["refusal"]["code"] = json!("window_not_key");
        for other in [
            changed("detail", json!("automation_pending")),
            changed("refused", json!("permissionsPending")),
            changed("dispatch", Value::Null),
            changed("dispatched", json!(true)),
            changed("effect", json!("unverifiable")),
            other_code,
            sent("ran"),
        ] {
            assert_eq!(name_disabled_item(other.clone()), other);
        }
    }
}
