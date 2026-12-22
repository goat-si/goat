//! When agents' own input was on its way, so a person's input can be told apart from it: port
//! of v1 apps/server/src/cua/agentInputLog.ts @ 25cd07b7ba5 (#1235).
//!
//! The driver posts its events through the same system state a person's keyboard and pointer
//! use, so an observed event is the agent's only when one of the agents' calls that posts that
//! kind of event was running then, or had just answered. Time alone is not enough: a person's key
//! during an agent's click is the person's. Every call that is not known to read counts as input
//! of the kinds its tool and arguments can post; tools that act through accessibility alone post
//! neither, so they never hide a person. All times are milliseconds from the owner's own clock.

use std::collections::HashMap;

use serde_json::Value;

/// A kind of system input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputKind {
    Keyboard,
    Pointer,
}

const BOTH: [InputKind; 2] = [InputKind::Keyboard, InputKind::Pointer];

/// An event this long before a call was sent is still a person's (v1 BEFORE_MS).
pub const BEFORE_MS: i64 = 50;
/// Events the driver posted can surface this long after its answer (v1 AFTER_MS).
pub const AFTER_MS: i64 = 500;
/// How long after the end of its cover a call is remembered, so the oldest event that can still
/// be judged (v1 KEEP_MS).
pub const KEEP_MS: i64 = 10_000;
/// An open call, and an unbroken run of calls of one kind, covers events for at most this long
/// (v1 OPEN_MS): past it a person's input is told apart even while calls keep coming.
pub const OPEN_MS: i64 = 10_000;

/// v1 READ_ONLY_TOOLS: reads post nothing.
const READ_ONLY_TOOLS: &[&str] = &[
    "check_permissions",
    "health_report",
    "get_guide",
    "list_apps",
    "list_windows",
    "get_accessibility_tree",
    "get_window_state",
    "wait_for_window_settle",
    "get_screen_size",
    "get_cursor_position",
    "verify_state",
    "zoom",
    "start_session",
    "end_session",
    "get_session",
    "list_sessions",
    "get_agent_cursor_state",
    "get_config",
    "set_agent_cursor_enabled",
    "set_agent_cursor_motion",
    "set_agent_cursor_theme",
    "set_agent_cursor_badge",
];
/// v1 SEMANTIC_TOOLS: accessibility, window management or a signal; no keyboard or pointer.
const SEMANTIC_TOOLS: &[&str] = &[
    "invoke_menu",
    "select_option",
    "bring_to_front",
    "launch_app",
    "kill_app",
    "set_window_frame",
];
const POINTER_TOOLS: &[&str] = &[
    "click",
    "double_click",
    "right_click",
    "drag",
    "move_cursor",
];
/// set_value can fall back to typing, so it counts as keyboard (v1).
const KEYBOARD_TOOLS: &[&str] = &["type_text", "press_key", "hotkey", "set_value"];

/// Whether a tool only reads (v1 isHistoryRead without the menu-bar-extras case, a tool the
/// capability manifest never allows).
pub fn is_read(tool: &str) -> bool {
    READ_ONLY_TOOLS.contains(&tool)
}

/// v1 computerUseTarget.movesPointer: move_cursor moves the real pointer only for the primary
/// desktop target; otherwise it moves the agent cursor overlay alone.
pub fn moves_pointer(args: &Value) -> bool {
    let has = |key: &str| args.get(key).is_some();
    if let Some(target) = args.get("target") {
        if has("scope") || has("pid") || has("window_id") {
            return false;
        }
        return target.get("kind").and_then(Value::as_str) == Some("desktop")
            && target.get("display_id").and_then(Value::as_str) == Some("primary")
            && target.as_object().is_some_and(|o| o.len() == 2);
    }
    args.get("scope").and_then(Value::as_str) == Some("desktop") && !has("pid") && !has("window_id")
}

/// The kinds of event a call can post: none for reads and accessibility-only tools (v1
/// inputKinds). Unknown tools post both.
pub fn input_kinds(tool: &str, args: &Value) -> Vec<InputKind> {
    if is_read(tool) || SEMANTIC_TOOLS.contains(&tool) {
        return vec![];
    }
    if tool == "move_cursor" && !moves_pointer(args) {
        return vec![];
    }
    if tool == "run_steps" {
        let Some(steps) = args.get("steps").and_then(Value::as_array) else {
            return BOTH.to_vec();
        };
        if steps.is_empty() {
            return BOTH.to_vec();
        }
        let mut combined = Vec::new();
        for step in steps {
            let Some(step_obj) = step.as_object() else {
                return BOTH.to_vec();
            };
            let Some(step_tool) = step_obj
                .get("tool")
                .or_else(|| step_obj.get("op"))
                .or_else(|| step_obj.get("action"))
                .and_then(Value::as_str)
            else {
                return BOTH.to_vec();
            };
            if step_tool == "run_steps" {
                return BOTH.to_vec();
            }
            let step_args = step_obj
                .get("args")
                .or_else(|| step_obj.get("arguments"))
                .unwrap_or(step);
            for kind in input_kinds(step_tool, step_args) {
                if !combined.contains(&kind) {
                    combined.push(kind);
                }
            }
        }
        return combined;
    }
    // A point makes a keyboard tool click there first; modifiers make a pointer tool press keys.
    let point =
        args.get("x").is_some_and(Value::is_number) || args.get("y").is_some_and(Value::is_number);
    let held = args.get("modifier").or_else(|| args.get("modifiers"));
    let modifiers = held
        .and_then(Value::as_array)
        .is_some_and(|m| !m.is_empty());
    if KEYBOARD_TOOLS.contains(&tool) {
        return if point {
            BOTH.to_vec()
        } else {
            vec![InputKind::Keyboard]
        };
    }
    // With a point or an element, scroll turns the wheel there; with neither it presses keys.
    if tool == "scroll" {
        return if point || args.get("element_token").is_some() {
            vec![InputKind::Pointer]
        } else {
            vec![InputKind::Keyboard]
        };
    }
    if POINTER_TOOLS.contains(&tool) {
        return if modifiers {
            vec![InputKind::Pointer, InputKind::Keyboard]
        } else {
            vec![InputKind::Pointer]
        };
    }
    BOTH.to_vec()
}

/// One call's cover of one kind: from just before it began until its tail, open while it runs.
#[derive(Debug, Clone, PartialEq)]
struct Span {
    key: Option<String>,
    from: i64,
    /// i64::MAX while open.
    to: i64,
}

/// Groups spans into unbroken runs, earliest first (v1 runsOf).
fn runs_of(spans: &[Span]) -> Vec<Vec<Span>> {
    let mut sorted = spans.to_vec();
    sorted.sort_by_key(|s| s.from);
    let mut runs: Vec<Vec<Span>> = Vec::new();
    let mut reach = i64::MIN;
    for span in sorted {
        let joins = !runs.is_empty() && span.from <= reach;
        reach = if joins { reach.max(span.to) } else { span.to };
        if let (true, Some(run)) = (joins, runs.last_mut()) {
            run.push(span);
        } else {
            runs.push(vec![span]);
        }
    }
    runs
}

fn bounds_of(run: &[Span]) -> (i64, i64) {
    (
        run.iter().map(|s| s.from).min().unwrap_or(i64::MAX),
        run.iter().map(|s| s.to).max().unwrap_or(i64::MIN),
    )
}

/// Keeps a run's history short (v1 compact): closed spans that end before every open span of
/// their run become one span; the earliest start of every run is kept.
fn compact(spans: &[Span]) -> Vec<Span> {
    runs_of(spans)
        .into_iter()
        .flat_map(|run| {
            let first_open = run
                .iter()
                .filter(|s| s.to == i64::MAX)
                .map(|s| s.from)
                .min()
                .unwrap_or(i64::MAX);
            let settled: Vec<&Span> = run.iter().filter(|s| s.to < first_open).collect();
            if settled.len() < 2 {
                return run;
            }
            let (Some(from), Some(to)) = (
                settled.iter().map(|s| s.from).min(),
                settled.iter().map(|s| s.to).max(),
            ) else {
                return run;
            };
            let mut out = vec![Span {
                key: None,
                from,
                to,
            }];
            out.extend(run.into_iter().filter(|s| s.to >= first_open));
            out
        })
        .collect()
}

#[derive(Debug, Clone)]
struct Open {
    start: i64,
    kinds: Vec<InputKind>,
}

#[derive(Debug, Clone)]
struct Done {
    start: i64,
    end: i64,
    kinds: Vec<InputKind>,
    /// Set for an open call kept after its OPEN_MS: it covers only while its owner is live.
    expired: Option<String>,
}

/// The agents' input calls of this host, open and recently finished (v1 makeAgentInputLog).
#[derive(Debug, Default)]
pub struct AgentInputLog {
    open: HashMap<String, Open>,
    done: Vec<Done>,
    keyboard: Vec<Span>,
    pointer: Vec<Span>,
}

impl AgentInputLog {
    #[cfg(test)]
    pub(super) fn retained_entries(&self) -> usize {
        self.open.len() + self.done.len() + self.keyboard.len() + self.pointer.len()
    }

    fn spans(&mut self, kind: InputKind) -> &mut Vec<Span> {
        match kind {
            InputKind::Keyboard => &mut self.keyboard,
            InputKind::Pointer => &mut self.pointer,
        }
    }

    fn opened(&mut self, key: &str, kinds: &[InputKind], at: i64) {
        for kind in kinds {
            self.spans(*kind).push(Span {
                key: Some(key.to_owned()),
                from: at.saturating_sub(BEFORE_MS),
                to: i64::MAX,
            });
        }
    }

    fn closed(&mut self, key: &str, kinds: &[InputKind], until: i64) {
        for kind in kinds {
            let spans = self.spans(*kind);
            if let Some(span) = spans
                .iter_mut()
                .find(|s| s.key.as_deref() == Some(key) && s.to == i64::MAX)
            {
                span.to = until;
            }
            let compacted = compact(spans);
            *spans = compacted;
        }
    }

    fn finish(&mut self, key: &str, call: Open, end: i64) {
        self.closed(key, &call.kinds, end.saturating_add(AFTER_MS));
        self.done.push(Done {
            start: call.start,
            end,
            kinds: call.kinds,
            expired: None,
        });
    }

    /// A call that can post `kinds` started (a repeated start for one key ends the earlier one).
    pub fn started(&mut self, key: &str, at: i64, kinds: &[InputKind]) {
        if let Some(earlier) = self.open.remove(key) {
            self.finish(key, earlier, at);
        }
        self.open.insert(
            key.to_owned(),
            Open {
                start: at,
                kinds: kinds.to_vec(),
            },
        );
        self.opened(key, kinds, at);
    }

    /// A call answered, was cancelled or cut off; true when it was open.
    pub fn ended(&mut self, key: &str, now: i64) -> bool {
        match self.open.remove(key) {
            Some(call) => {
                self.finish(key, call, now);
                true
            }
            None => false,
        }
    }

    /// Every open call ends (the driver child stopped); returns their keys.
    pub fn end_all(&mut self, now: i64) -> Vec<String> {
        let open: Vec<(String, Open)> = self.open.drain().collect();
        let keys = open.iter().map(|(k, _)| k.clone()).collect();
        for (key, call) in open {
            self.finish(&key, call, now);
        }
        keys
    }

    /// Forgets what can no longer cover an event near `now` (v1 prune). `now` comes from the
    /// owner's clock, never from a report.
    pub fn prune(&mut self, now: i64) {
        let expired: Vec<String> = self
            .open
            .iter()
            .filter(|(_, c)| now.saturating_sub(c.start) > OPEN_MS)
            .map(|(k, _)| k.clone())
            .collect();
        for key in expired {
            let Some(call) = self.open.remove(&key) else {
                continue;
            };
            self.closed(&key, &call.kinds, call.start.saturating_add(OPEN_MS));
            self.done.push(Done {
                start: call.start,
                end: call.start.saturating_add(OPEN_MS - AFTER_MS),
                kinds: call.kinds,
                expired: Some(key),
            });
        }
        self.done
            .retain(|c| now.saturating_sub(c.end.saturating_add(AFTER_MS)) < KEEP_MS);
        for kind in BOTH {
            let kept: Vec<Span> = runs_of(self.spans(kind))
                .into_iter()
                .filter(|run| now.saturating_sub(bounds_of(run).1) < KEEP_MS)
                .flatten()
                .collect();
            *self.spans(kind) = kept;
        }
    }

    /// Whether the log still holds every call that could cover an event at `at`.
    pub fn remembers(at: i64, now: i64) -> bool {
        now.saturating_sub(at) < KEEP_MS
    }

    /// Whether an event of `kind` (None = unknown kind, always a person's) at `at` falls inside
    /// the agents' own input of that kind, for no longer than OPEN_MS into an unbroken run.
    /// `live` says which open calls still count (an ended owner's calls cover nothing).
    pub fn is_agents(&self, at: i64, kind: Option<InputKind>, live: &dyn Fn(&str) -> bool) -> bool {
        let Some(kind) = kind else {
            return false;
        };
        if !self.is_covered(at, Some(kind), live) {
            return false;
        }
        let spans = match kind {
            InputKind::Keyboard => &self.keyboard,
            InputKind::Pointer => &self.pointer,
        };
        // No run on record for covered input: err toward the person.
        runs_of(spans)
            .iter()
            .map(|run| bounds_of(run))
            .find(|(from, to)| *from <= at && at <= *to)
            .is_some_and(|(from, _)| at.saturating_sub(from) <= OPEN_MS)
    }

    /// Whether a live agent call that posts `kind` covered an event at `at`, without v1's run
    /// cap: the screen pause uses it, so an agent's own long run of input never pauses the host.
    pub fn is_covered(
        &self,
        at: i64,
        kind: Option<InputKind>,
        live: &dyn Fn(&str) -> bool,
    ) -> bool {
        let Some(kind) = kind else {
            return false;
        };
        self.open
            .iter()
            .filter(|(key, _)| live(key))
            .map(|(_, c)| {
                (
                    &c.kinds,
                    c.start.saturating_sub(BEFORE_MS),
                    c.start.saturating_add(OPEN_MS),
                )
            })
            .chain(
                self.done
                    .iter()
                    .filter(|c| c.expired.as_deref().is_none_or(live))
                    .map(|c| {
                        (
                            &c.kinds,
                            c.start.saturating_sub(BEFORE_MS),
                            c.end.saturating_add(AFTER_MS),
                        )
                    }),
            )
            .any(|(kinds, from, to)| kinds.contains(&kind) && from <= at && at <= to)
    }

    /// How many calls the log still holds, open or finished.
    pub fn size(&self) -> usize {
        self.open.len() + self.done.len()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ALL: &dyn Fn(&str) -> bool = &|_| true;

    #[test]
    fn kinds_follow_the_tool_and_its_arguments() {
        use InputKind::*;
        assert!(input_kinds("get_window_state", &json!({})).is_empty());
        assert!(
            input_kinds("invoke_menu", &json!({})).is_empty(),
            "accessibility only"
        );
        assert_eq!(input_kinds("type_text", &json!({"text": "a"})), [Keyboard]);
        assert_eq!(
            input_kinds("type_text", &json!({"text": "a", "x": 1, "y": 2})),
            [Keyboard, Pointer]
        );
        assert_eq!(input_kinds("click", &json!({"x": 1})), [Pointer]);
        assert_eq!(
            input_kinds("click", &json!({"modifier": ["cmd"]})),
            [Pointer, Keyboard]
        );
        assert_eq!(
            input_kinds("scroll", &json!({"element_token": "s:1"})),
            [Pointer]
        );
        assert_eq!(input_kinds("scroll", &json!({})), [Keyboard]);
        assert!(
            input_kinds("move_cursor", &json!({"pid": 1, "window_id": 2})).is_empty(),
            "overlay only"
        );
        assert_eq!(
            input_kinds(
                "move_cursor",
                &json!({"target": {"kind": "desktop", "display_id": "primary"}})
            ),
            [Pointer]
        );
        assert_eq!(
            input_kinds("run_script", &json!({})),
            [Keyboard, Pointer],
            "opaque posts both"
        );
    }

    #[test]
    fn a_persons_input_of_another_kind_during_an_agents_call_is_the_persons() {
        let mut log = AgentInputLog::default();
        log.started("c1", 1_000, &[InputKind::Pointer]);
        assert!(log.is_agents(1_100, Some(InputKind::Pointer), ALL));
        assert!(
            !log.is_agents(1_100, Some(InputKind::Keyboard), ALL),
            "a key during a click"
        );
        assert!(
            !log.is_agents(1_100, None, ALL),
            "unknown kind is a person's"
        );
        assert!(log.is_agents(1_000 - BEFORE_MS, Some(InputKind::Pointer), ALL));
        assert!(!log.is_agents(1_000 - BEFORE_MS - 1, Some(InputKind::Pointer), ALL));
    }

    #[test]
    fn a_finished_call_covers_its_tail_then_nothing() {
        let mut log = AgentInputLog::default();
        log.started("c1", 1_000, &[InputKind::Keyboard]);
        assert!(log.ended("c1", 2_000));
        assert!(log.is_agents(2_000 + AFTER_MS, Some(InputKind::Keyboard), ALL));
        assert!(!log.is_agents(2_000 + AFTER_MS + 1, Some(InputKind::Keyboard), ALL));
        assert!(!log.ended("c1", 2_100), "already closed");
    }

    #[test]
    fn an_unbroken_run_stops_covering_after_open_ms() {
        // Back-to-back calls of one kind keep a run going, but past OPEN_MS from its start a
        // person's input of that kind is a person's again.
        let mut log = AgentInputLog::default();
        let mut t = 0;
        for i in 0..30 {
            let key = format!("c{i}");
            log.started(&key, t, &[InputKind::Keyboard]);
            log.ended(&key, t + 400);
            t += 500;
        }
        assert!(log.is_agents(5_000, Some(InputKind::Keyboard), ALL));
        assert!(
            !log.is_agents(12_000, Some(InputKind::Keyboard), ALL),
            "past OPEN_MS in one run"
        );
    }

    #[test]
    fn an_ended_owners_open_call_covers_nothing_and_pruning_forgets_old_calls() {
        let mut log = AgentInputLog::default();
        log.started("dead\u{0}c1", 1_000, &[InputKind::Pointer]);
        let live = |key: &str| !key.starts_with("dead");
        assert!(!log.is_agents(1_100, Some(InputKind::Pointer), &live));
        log.prune(1_000 + OPEN_MS + KEEP_MS + 1);
        assert_eq!(log.size(), 0);
        assert!(
            !AgentInputLog::remembers(0, KEEP_MS),
            "older than KEEP_MS cannot be judged"
        );
        assert!(AgentInputLog::remembers(1, KEEP_MS));
    }

    #[test]
    fn run_steps_input_kinds_reflects_step_tools_instead_of_blindly_reporting_both() {
        let keys_only = serde_json::json!({
            "steps": [
                {"tool": "press_key", "args": {"key": "2"}},
                {"tool": "press_key", "args": {"key": "3"}}
            ]
        });
        assert_eq!(
            input_kinds("run_steps", &keys_only),
            vec![InputKind::Keyboard]
        );

        let click_and_key = serde_json::json!({
            "steps": [
                {"tool": "click", "args": {"x": 10, "y": 20}},
                {"tool": "press_key", "args": {"key": "a"}}
            ]
        });
        assert_eq!(
            input_kinds("run_steps", &click_and_key),
            vec![InputKind::Pointer, InputKind::Keyboard]
        );

        let empty = serde_json::json!({"steps": []});
        assert_eq!(input_kinds("run_steps", &empty), BOTH.to_vec());

        let nested = serde_json::json!({"steps": [{"tool": "run_steps", "args": {"steps": []}}]});
        assert_eq!(input_kinds("run_steps", &nested), BOTH.to_vec());

        let unknown = serde_json::json!({"steps": [{"tool": "mystery_tool", "args": {}}]});
        assert_eq!(input_kinds("run_steps", &unknown), BOTH.to_vec());

        let scroll_keys =
            serde_json::json!({"steps": [{"tool": "scroll", "args": {"direction": "down"}}]});
        assert_eq!(
            input_kinds("run_steps", &scroll_keys),
            vec![InputKind::Keyboard]
        );

        let hover_window = serde_json::json!({"steps": [{"tool": "move_cursor", "args": {"pid": 1, "window_id": 2}}]});
        assert_eq!(
            input_kinds("run_steps", &hover_window),
            Vec::<InputKind>::new()
        );

        let flat_op = serde_json::json!({"steps": [{"op": "press_key", "key": "a"}]});
        assert_eq!(
            input_kinds("run_steps", &flat_op),
            vec![InputKind::Keyboard]
        );
    }
}
