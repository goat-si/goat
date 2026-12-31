//! A pause after each write an agent makes on a tab, for sites that turn fast input away. Off unless [PACE_ENV]
//! is set.
//!
//! The answer to the write is held back, so what follows starts after the pause. A pause before a write would lie
//! between the lookup of its element and the input, and the page could put another element in that place.

use super::args::refused;
use super::{TabMethod, first_arg};
use crate::screen::child::tab_call::classify_tab_press_key_clipboard_chord;
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::time::Instant;

/// The host switch with the pause in milliseconds. Unset and 0 mean no pause, and more than [MAX_PAUSE] means that.
const PACE_ENV: &str = "GOAT2_BROWSER_PACE_MS";
const MAX_PAUSE: Duration = Duration::from_secs(5);
/// What a pause leaves of the cell's time, so that the answer still arrives.
const LEFT_FOR_ANSWER: Duration = Duration::from_millis(500);

static PAUSE: LazyLock<Duration> = LazyLock::new(|| {
    let value = std::env::var(PACE_ENV).ok();
    parse_pause(value.as_deref()).unwrap_or_else(|unknown| {
        tracing::warn!(value = %unknown, "{PACE_ENV} is not a number of milliseconds; tab input is not paced");
        Duration::ZERO
    })
});

fn parse_pause(value: Option<&str>) -> Result<Duration, String> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(Duration::ZERO),
        Some(raw) => match raw.parse() {
            Ok(ms) => Ok(Duration::from_millis(ms).min(MAX_PAUSE)),
            Err(_) => Err(raw.to_owned()),
        },
    }
}

/// Refuses a write when the cell has no time left for a pause: the last writes would go out without one. The first
/// call of an action needs time for the second as well, or the action would stop halfway.
pub(super) fn before(method: TabMethod, frame: &Value, deadline: Instant) -> Option<Value> {
    let need = match goes_on(frame) {
        true => LEFT_FOR_ANSWER * 3,
        false if is_step(method, frame) => LEFT_FOR_ANSWER,
        false => return None,
    };
    (!PAUSE.is_zero() && !has_time(need, deadline)).then(|| {
        refused(
            "not_sent",
            "This host pauses after each write on a tab, and the cell has no time left for that; nothing was sent.",
            "Run the remaining steps in a new cell.",
        )
    })
}

fn has_time(need: Duration, deadline: Instant) -> bool {
    Instant::now() + need < deadline
}

/// Whether the cell sends another call for the same action, such as the secret after the click on its field.
fn goes_on(frame: &Value) -> bool {
    first_arg(frame)["continues"] == true
}

/// Waits after a call that a site saw as a step of its visitor.
pub(super) async fn after(
    method: TabMethod,
    frame: &Value,
    may_have_landed: bool,
    deadline: Instant,
) {
    if may_have_landed && is_step(method, frame) {
        rest(*PAUSE, deadline).await;
    }
}

/// A copy, cut or paste key does not count: a pause would make the time longer in which a copy of the person looks
/// like one of the agent. [TabMethod::Paste] never touches the clipboard and does. Neither does a secret fill, which holds the permit of the vault, nor the click that begins an
/// action of two calls, such as a secret for a field.
fn is_step(method: TabMethod, frame: &Value) -> bool {
    match method {
        _ if goes_on(frame) => false,
        TabMethod::PressKey => first_arg(frame)
            .as_object()
            .and_then(classify_tab_press_key_clipboard_chord)
            .is_none(),
        TabMethod::Open
        | TabMethod::Navigate
        | TabMethod::Back
        | TabMethod::Forward
        | TabMethod::Reload
        | TabMethod::Click
        | TabMethod::RightClick
        | TabMethod::TypeText
        | TabMethod::Paste
        | TabMethod::SetValue
        | TabMethod::Select
        | TabMethod::Drag
        | TabMethod::Upload => true,
        _ => false,
    }
}

async fn rest(pause: Duration, deadline: Instant) {
    let now = Instant::now();
    let until = (now + pause).min(deadline.checked_sub(LEFT_FOR_ANSWER).unwrap_or(now));
    if until > now {
        tokio::time::sleep_until(until).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test(start_paused = true)]
    async fn only_steps_pause_and_a_pause_leaves_time_for_the_answer() {
        let set = [None, Some(" "), Some("0"), Some("250"), Some("999999")];
        let pauses = set.map(|value| parse_pause(value).unwrap().as_millis());
        assert_eq!(pauses, [0, 0, 0, 250, 5_000]);
        assert_eq!(parse_pause(Some("fast")), Err("fast".to_owned()));

        let key = |key: &str| json!({"args": [{"key": key, "modifiers": ["ctrl"]}]});
        for (method, frame, step) in [
            (TabMethod::Click, json!({}), true),
            (
                TabMethod::Click,
                json!({"args": [{"continues": true}]}),
                false,
            ),
            (TabMethod::PressKey, key("Enter"), true),
            (TabMethod::PressKey, key("c"), false),
            (TabMethod::FillSecret, json!({}), false),
            (TabMethod::Observe, json!({}), false),
        ] {
            assert_eq!(is_step(method, &frame), step, "{method:?} {frame}");
        }

        let start = Instant::now();
        let deadline = start + Duration::from_millis(1_200);
        for ended in [0, 400, 700, 700] {
            rest(
                Duration::from_millis(if ended == 0 { 0 } else { 400 }),
                deadline,
            )
            .await;
            assert_eq!(start.elapsed().as_millis(), ended);
            assert_eq!(has_time(LEFT_FOR_ANSWER, deadline), ended < 700);
        }
    }
}
