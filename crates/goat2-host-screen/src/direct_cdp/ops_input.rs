//! Input ops (parity with the retired Node helper's tabActions.ts and tabDrag.ts): click, hover,
//! type_text, press_key, scroll, set_value, drag, select, select_text, through CDP `Input.*` on
//! the tab session and the isolated-world element registry (element refs are ids assigned by the
//! observe walker in the same world).
//!
//! Effect semantics follow the TS: a refusal before anything touched the page, `unknown
//! lost_channel` once the effect may have started (scrolling an element into view counts).

use super::outcome::{lost_channel, refused};
use super::tab::TabHandle;
use serde_json::{Map, Value};

mod actions;
mod checked;
mod dispatch;
mod drag;
mod landing;
mod target;

pub(crate) use {
    checked::PROBE_CHECKED_FN, dispatch::ACTIVE_INPUT_KIND_FN, drag::DRAG_SOURCE_FN,
    landing::FOCUSED_THROUGH_FN, landing::HOLDS_FOCUS_FN, target::FRAMES_OF_ELEMENT_FN,
};

use dispatch::{click_at, dispatch, expired, mouse};
use landing::{HitTest, Landing, resolve_point};
#[cfg(test)]
pub(crate) use target::parse_role_selector;
pub(crate) use target::{
    RoleNameMatcher, Target, compile_role_regex, matches_role_name, parse_role_selector_spec,
    parse_target, resolve_node,
};
use target::{is_screenshot_point, resolve_clicked, resolve_element};

/// Whether the op already touched the page (tabActions.ts EffectState).
#[derive(Default)]
struct Effect {
    started: bool,
}

impl Effect {
    fn fail(&self, reason: &str) -> Value {
        if self.started {
            lost_channel()
        } else {
            refused(reason)
        }
    }
}

/// One click op on a target.
struct Click<'a> {
    button: &'a str,
    count: u64,
    modifiers: &'a [String],
    opens_chooser: bool,
}

impl Click<'_> {
    /// Clicks the target where it takes the click, or refuses.
    async fn press(
        &self,
        handle: &TabHandle,
        target: &Target,
        effect: &mut Effect,
        retry: Option<(&checked::Checkable, bool)>,
    ) -> Result<(), Value> {
        let hit = HitTest {
            button: self.button,
            file_input: self.opens_chooser,
        };
        let Landing { on, x, y, element } =
            resolve_point(handle, target, Some(hit), effect).await?;
        if let Some((check, want)) = retry
            && !check.still_needed(&on, element, want).await
        {
            return Err(effect.fail("field_mismatch"));
        }
        if expired(handle) {
            return Err(effect.fail("expired"));
        }
        effect.started = true;
        click_at(&on, x, y, self.button, self.count, self.modifiers)
            .await
            .map_err(|_| lost_channel())
    }
}

/// Resolves and clicks a trigger target for `Page.fileChooserOpened` interception.
pub(crate) async fn click_target_for_chooser(
    handle: &TabHandle,
    target: &Target,
) -> Result<(), Value> {
    let click = Click {
        button: "left",
        count: 1,
        modifiers: &[],
        opens_chooser: true,
    };
    click
        .press(handle, target, &mut Effect::default(), None)
        .await
}

/// Runs one input op.
pub(crate) async fn run(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
    _upload_roots: &[std::path::PathBuf],
) -> Value {
    let mut effect = Effect::default();
    match op {
        "click" => actions::run_click(handle, request, &mut effect).await,
        "hover" => actions::run_hover(handle, request, &mut effect).await,
        "type_text" => actions::run_type_text(handle, request, &mut effect).await,
        "press_key" => actions::run_press_key(handle, request).await,
        "scroll" => actions::run_scroll(handle, request, &mut effect).await,
        "set_value" => actions::run_set_value(handle, request, &mut effect).await,
        "select" => actions::run_select(handle, request).await,
        "select_text" => actions::run_select_text(handle, request).await,
        "drag" => drag::run(handle, request).await,
        _ => refused("unsupported_op"),
    }
}

#[cfg(test)]
use {
    dispatch::parse_modifiers, serde_json::json, tokio::time::Instant,
    unicode_normalization::UnicodeNormalization,
};

#[cfg(test)]
#[path = "ops_input_tests.rs"]
mod tests;
