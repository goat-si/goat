//! The names a tool goes by on the wire.
//!
//! GOAT speaks of its inputs and cursor settings by the names of the 0.79 driver. cua-driver 0.87.0 folded several of
//! those tools into others: a right click is a click with the right button, move_cursor is hover, and the cursor's
//! settings are one tool. This file says it in the running driver's words, in the one place a call leaves the host.
//! The capability manifest names wire tools, so a name that has no counterpart (zoom) is outside it and is refused.

use serde_json::{Map, Value, json};

use super::{CuaDriver, ToolParamSupport};
use crate::cua::manifest::{self, ToolSet};

impl CuaDriver {
    /// Which tools this driver has, negotiated from its advertised `tools/list` once probed and
    /// falling back to [ToolSet::of_version] before probing.
    pub(crate) fn tool_set(&self) -> ToolSet {
        if let Some(advertised) = self.advertised_tool_params.get() {
            ToolSet::from_advertised_tools(&self.version, advertised.keys().map(String::as_str))
        } else {
            ToolSet::of_version(&self.version)
        }
    }

    /// The capability manifest for "applications" on this running driver: negotiated from its
    /// advertised tools so post-0.87 dual-surface drivers keep split tools without version tables.
    pub(crate) async fn capability_manifest(
        &self,
        applications: &[manifest::AdmittedApp],
        read_only: bool,
    ) -> String {
        let tool_set = self.probe_tool_set().await;
        let advertised = self.advertised_tool_params.get();
        let mut tools: Vec<&'static str> = match advertised {
            Some(map) => tool_set
                .startup_tools(read_only)
                .into_iter()
                .filter(|tool| self.manifest_allows_tool(tool) || map.contains_key(*tool))
                .collect(),
            None => tool_set.startup_tools(read_only),
        };
        for extra in tool_set.extra_tools(read_only) {
            if !tools.contains(&extra)
                && (self.manifest_allows_tool(extra)
                    || self.tool_supported(extra).await == ToolParamSupport::Supported)
            {
                tools.push(extra);
            }
        }
        manifest::capability_manifest(applications, Some(&tools))
    }
}

/// What a driver with "tools" calls "tool".
pub(super) fn wire_name(tools: ToolSet, tool: &str) -> &str {
    match (tools, tool) {
        (ToolSet::Merged, "right_click") => "click",
        (ToolSet::Merged, "move_cursor") => "hover",
        (ToolSet::Merged, "set_agent_cursor_enabled" | "set_agent_cursor_badge") => {
            "set_agent_cursor"
        }
        _ => tool,
    }
}

/// The arguments of a call to "tool" as a driver with "tools" takes them under its [wire_name].
pub(super) fn wire_args(
    tools: ToolSet,
    tool: &str,
    mut args: Map<String, Value>,
) -> Map<String, Value> {
    if tools == ToolSet::Split {
        return args;
    }
    match tool {
        "right_click" => {
            args.insert("button".into(), json!("right"));
        }
        "set_agent_cursor_badge" => {
            let badge: Map<String, Value> = args
                .remove_entry("show_session_label")
                .into_iter()
                .collect();
            args.insert("badge".into(), Value::Object(badge));
        }
        // The cursor has one look now, and a session no capture scope.
        "start_session" => {
            for gone in ["cursor_theme", "cursor_motion", "capture_scope"] {
                args.remove(gone);
            }
        }
        "run_steps" => {
            for step in args
                .get_mut("steps")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                step_to_wire(tools, step);
            }
        }
        _ => {}
    }
    args
}

fn step_to_wire(tools: ToolSet, step: &mut Value) {
    let Some(step) = step.as_object_mut() else {
        return;
    };
    let (Some(Value::String(tool)), Some(Value::Object(args))) =
        (step.get("tool").cloned(), step.get("args").cloned())
    else {
        return;
    };
    step.insert("tool".into(), json!(wire_name(tools, &tool)));
    step.insert("args".into(), Value::Object(wire_args(tools, &tool, args)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(tools: ToolSet, tool: &str, args: Value) -> (String, Value) {
        let Value::Object(args) = args else {
            panic!("an object")
        };
        let name = wire_name(tools, tool).to_owned();
        (name, Value::Object(wire_args(tools, tool, args)))
    }

    #[test]
    fn a_driver_with_the_split_tools_gets_every_call_as_it_is() {
        for tool in [
            "right_click",
            "move_cursor",
            "set_agent_cursor_badge",
            "start_session",
            "zoom",
        ] {
            let args = json!({"session": "s", "cursor_theme": {"theme_id": "t"}, "show_session_label": true});
            assert_eq!(
                wire(ToolSet::Split, tool, args.clone()),
                (tool.to_owned(), args)
            );
        }
    }

    #[test]
    fn a_driver_with_the_merged_tools_gets_them_in_its_words() {
        for (tool, args, name, said) in [
            (
                "right_click",
                json!({"x": 1, "modifier": ["shift"]}),
                "click",
                json!({"x": 1, "modifier": ["shift"], "button": "right"}),
            ),
            (
                "click",
                json!({"x": 1, "button": "middle"}),
                "click",
                json!({"x": 1, "button": "middle"}),
            ),
            (
                "move_cursor",
                json!({"x": 1, "y": 2}),
                "hover",
                json!({"x": 1, "y": 2}),
            ),
            (
                "set_agent_cursor_enabled",
                json!({"session": "s", "enabled": false}),
                "set_agent_cursor",
                json!({"session": "s", "enabled": false}),
            ),
            (
                "set_agent_cursor_badge",
                json!({"session": "s", "show_session_label": true}),
                "set_agent_cursor",
                json!({"session": "s", "badge": {"show_session_label": true}}),
            ),
            (
                "start_session",
                json!({"session": "s", "cursor_theme": {}, "cursor_motion": {}, "cursor_badge": {"show_session_label": false}}),
                "start_session",
                json!({"session": "s", "cursor_badge": {"show_session_label": false}}),
            ),
            (
                "run_steps",
                json!({"pid": 1, "steps": [{"tool": "right_click", "args": {"x": 1}}, {"tool": "press_key", "args": {"key": "a"}}, 5]}),
                "run_steps",
                json!({"pid": 1, "steps": [{"tool": "click", "args": {"x": 1, "button": "right"}}, {"tool": "press_key", "args": {"key": "a"}}, 5]}),
            ),
            ("zoom", json!({"x1": 0}), "zoom", json!({"x1": 0})),
        ] {
            assert_eq!(
                wire(ToolSet::Merged, tool, args),
                (name.to_owned(), said),
                "{tool}"
            );
        }
    }
}
