//! Whether a window is a private browser window, by what this driver last said of it. Every window read and window
//! list passes here, so a cached page, another handle or an old list cannot vouch for a window. The engine keeps one
//! record and hands it to each new driver, which starts with the private windows and no ordinary one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::*;
use crate::cua::desktop::driver_replies::{driver_error, driver_refusal_code, driver_value};
use crate::cua::desktop::observe::window_title_of;
use crate::cua::desktop::windows::{check_window_reply_state, listing_proves_absent};
use crate::cua::private_mode::is_private_browsing_title;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Ordinary,
    /// Stays until a read shows an ordinary title.
    Private,
}

/// A process and one of its windows.
type Window = (u64, u64);

#[derive(Default)]
pub(in crate::cua) struct WindowPrivacy(Mutex<HashMap<Window, Seen>>);

fn window_of(from: &Value) -> Option<Window> {
    let number = |key: &str| from.get(key).and_then(Value::as_u64);
    Some((number("pid")?, number("window_id")?))
}

impl WindowPrivacy {
    fn windows(&self) -> std::sync::MutexGuard<'_, HashMap<Window, Seen>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A read that fails, is refused or is given up must not leave the verdict of the one before it.
    pub(super) fn read_starts(&self, args: &Value) {
        let read = window_of(args);
        self.windows()
            .retain(|window, seen| Some(*window) != read || *seen == Seen::Private);
    }

    pub(super) fn note_read(&self, args: &Value, envelope: &Value) {
        let Some(window) = window_of(args) else {
            return;
        };
        if matches!(
            driver_refusal_code(envelope),
            Some("private_mode" | "private" | "private_window" | "private_surface")
        ) {
            self.windows().insert(window, Seen::Private);
            return;
        }
        let state = driver_value(envelope).and_then(Value::as_object);
        if driver_error(envelope, Some("get_window_state"), Some(args)).is_some()
            || check_window_reply_state(state, window.0, window.1, false, false).is_err()
        {
            return;
        }
        let title = state.and_then(window_title_of).unwrap_or_default();
        let mut windows = self.windows();
        if is_private_browsing_title(&title, None) {
            windows.insert(window, Seen::Private);
        } else if title.trim().is_empty() {
            windows.entry(window).or_insert(Seen::Ordinary);
        } else {
            windows.insert(window, Seen::Ordinary);
        }
    }

    /// A list can only take trust away. Its titles may lag behind the windows, and a window it no longer has is gone,
    /// so its id may come back as another window.
    pub(super) fn note_list(&self, tool: &str, args: &Value, envelope: &Value) {
        let value = driver_value(envelope);
        let Some(rows) = value
            .and_then(|value| value.get("windows"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let asked_pid = args.get("pid").and_then(Value::as_u64);
        let on_screen_only = args.get("on_screen_only") == Some(&Value::Bool(true));
        let listed: Vec<(Window, bool)> = rows
            .iter()
            .filter_map(|row| {
                let pid = row.get("pid").and_then(Value::as_u64).or(asked_pid)?;
                let window = row.get("window_id").and_then(Value::as_u64)?;
                let title = row.get("title").and_then(Value::as_str).unwrap_or("");
                Some(((pid, window), is_private_browsing_title(title, None)))
            })
            .collect();
        let mut windows = self.windows();
        if tool == "list_windows" && !on_screen_only {
            windows.retain(|window, seen| {
                *seen == Seen::Private
                    || asked_pid.is_some_and(|pid| pid != window.0)
                    || listed.iter().any(|(row, _)| row == window)
                    || !listing_proves_absent(value, window.1)
            });
        }
        for (window, _) in listed.into_iter().filter(|(_, private)| *private) {
            windows.insert(window, Seen::Private);
        }
    }

    fn seen(&self, pid: u64, window: u64) -> Option<Seen> {
        self.windows().get(&(pid, window)).copied()
    }
}

impl CuaDriver {
    /// Whether the last read of this window succeeded and did not show a private browser window.
    pub fn read_as_ordinary(&self, pid: u64, window: u64) -> bool {
        self.window_privacy.seen(pid, window) == Some(Seen::Ordinary)
    }

    /// Takes over the engine's record. What an earlier driver read as ordinary must be read again.
    pub(in crate::cua) fn adopt_window_privacy(&mut self, record: &Arc<WindowPrivacy>) {
        record.windows().retain(|_, seen| *seen == Seen::Private);
        self.window_privacy = record.clone();
    }

    /// The host is about to refuse or judge this window by a private title it kept.
    pub fn mark_private(&self, pid: u64, window: u64) {
        self.window_privacy
            .windows()
            .insert((pid, window), Seen::Private);
    }

    /// Whether the driver refused or named this window as private, and no read showed an ordinary title since.
    pub fn seen_as_private(&self, pid: u64, window: u64) -> bool {
        self.window_privacy.seen(pid, window) == Some(Seen::Private)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reply(state: Value) -> Value {
        json!({"status": "ok", "result": {"isError": false, "structuredContent": state}})
    }

    /// What is known of window 7 of process 42 after these read replies.
    fn after_reads(replies: &[Value]) -> Option<Seen> {
        let privacy = WindowPrivacy::default();
        let args = json!({"pid": 42, "window_id": 7});
        for reply in replies {
            privacy.read_starts(&args);
            privacy.note_read(&args, reply);
        }
        privacy.seen(42, 7)
    }

    fn titled(key: &str, title: &str) -> Value {
        reply(json!({"pid": 42, "window_id": 7, key: title}))
    }

    #[test]
    fn only_a_whole_answer_about_the_window_counts_as_a_read() {
        let refused = json!({"status": "ok", "result": {"isError": true, "structuredContent": {"code": "private_mode", "effect": "refused"}}});
        let failed = json!({"status": "ok", "result": {"isError": true, "structuredContent": {"code": "busy", "effect": "refused"}}});
        let private = titled("window_title", "Account - Incognito");
        let ordinary = titled("window_title", "Account");
        let untitled = titled("window_title", "");
        for (replies, seen) in [
            (vec![ordinary.clone()], Some(Seen::Ordinary)),
            (vec![untitled.clone()], Some(Seen::Ordinary)),
            (
                vec![reply(json!({"code": "primitive_reply_too_large"}))],
                None,
            ),
            (
                vec![reply(
                    json!({"pid": 42, "window_id": 8, "window_title": "Account"}),
                )],
                None,
            ),
            (vec![ordinary.clone(), failed], None),
            (
                vec![titled("title", "Account - Incognito")],
                Some(Seen::Private),
            ),
            (vec![refused.clone(), untitled.clone()], Some(Seen::Private)),
            (vec![private.clone(), untitled], Some(Seen::Private)),
            (vec![private, refused, ordinary], Some(Seen::Ordinary)),
        ] {
            assert_eq!(after_reads(&replies), seen, "{replies:?}");
        }
    }

    #[test]
    fn a_list_only_takes_trust_away() {
        let list = |rows: Value| reply(json!({"windows": rows}));
        let row =
            |window: u64, title: &str| json!({"pid": 42, "window_id": window, "title": title});
        let ordinary = || {
            let privacy = WindowPrivacy::default();
            privacy.note_read(
                &json!({"pid": 42, "window_id": 7}),
                &titled("window_title", "Account"),
            );
            privacy
        };
        for (args, rows, seen) in [
            (
                json!({"pid": 42}),
                json!([row(7, "Other")]),
                Some(Seen::Ordinary),
            ),
            (
                json!({"pid": 42}),
                json!([row(7, "Account - Incognito")]),
                Some(Seen::Private),
            ),
            (json!({"pid": 42}), json!([row(8, "Other")]), None),
            (json!({}), json!([]), None),
            (json!({"pid": 43}), json!([]), Some(Seen::Ordinary)),
            (
                json!({"on_screen_only": true}),
                json!([]),
                Some(Seen::Ordinary),
            ),
        ] {
            let privacy = ordinary();
            privacy.note_list("list_windows", &args, &list(rows.clone()));
            assert_eq!(privacy.seen(42, 7), seen, "{args} {rows}");
        }
        for incomplete in [
            json!({"windows": [], "enumeration_complete": false}),
            json!({"windows": [], "authoritative_window_ids": [7]}),
        ] {
            let privacy = ordinary();
            privacy.note_list(
                "list_windows",
                &json!({"pid": 42}),
                &reply(incomplete.clone()),
            );
            assert_eq!(privacy.seen(42, 7), Some(Seen::Ordinary), "{incomplete}");
        }
        let launched = ordinary();
        launched.note_list(
            "launch_app",
            &json!({}),
            &list(json!([row(8, "Incognito")])),
        );
        assert_eq!(
            launched.seen(42, 7),
            Some(Seen::Ordinary),
            "a launch lists only its own"
        );
        assert_eq!(launched.seen(42, 8), Some(Seen::Private));
        let unread = WindowPrivacy::default();
        unread.note_list(
            "list_windows",
            &json!({"pid": 42}),
            &list(json!([row(7, "Account")])),
        );
        assert_eq!(unread.seen(42, 7), None);
        assert_eq!(ordinary().seen(43, 7), None, "another process's window");
    }
}
