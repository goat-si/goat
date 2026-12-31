use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::approval_identity::RecordedApprovalSnapshot;
use crate::policy::{ChangedPaths, changed_paths_of_tool_call};

pub(crate) const SINGLE_PATH_KEYS: &[&str] = &[
    "path",
    "Path",
    "filePath",
    "file_path",
    "TargetFile",
    "target_file",
    "targetFile",
    "filename",
    "fileName",
    "absolute_path",
    "absolutePath",
];

const ARRAY_PATH_KEYS: &[&str] = &["paths", "files"];

const MOVE_SOURCE_KEYS: &[&str] = &[
    "oldPath",
    "old_path",
    "source",
    "src",
    "from",
    "sourcePath",
    "source_path",
];

const MOVE_DEST_KEYS: &[&str] = &[
    "newPath",
    "new_path",
    "destination",
    "dest",
    "dst",
    "to",
    "destinationPath",
    "destination_path",
    "targetPath",
    "target_path",
];

#[derive(Default)]
pub(super) struct ExtractedPaths {
    pub(super) entries: Vec<String>,
    seen: HashSet<String>,
    covered_endpoints: HashSet<String>,
    pub(super) has_unknown: bool,
}

impl ExtractedPaths {
    fn push_single(&mut self, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            self.has_unknown = true;
            return;
        }
        if self.covered_endpoints.contains(trimmed) {
            return;
        }
        if self.seen.insert(trimmed.to_owned()) {
            self.entries.push(trimmed.to_owned());
        }
    }

    fn push_move(&mut self, old: &str, new: &str) {
        let old = old.trim();
        let new = new.trim();
        if old.is_empty() || new.is_empty() {
            self.has_unknown = true;
            return;
        }
        let pair = format!("{old} -> {new}");
        self.covered_endpoints.insert(old.to_owned());
        self.covered_endpoints.insert(new.to_owned());
        // Drop standalone entries for endpoints now represented by the move pair.
        self.entries.retain(|e| e != old && e != new);
        if self.seen.insert(pair.clone()) {
            self.entries.push(pair);
        }
    }

    fn collect_locations(&mut self, locations: Option<&Value>) {
        let Some(locations) = locations else {
            return;
        };
        if locations.is_null() {
            return;
        }
        let Some(list) = locations.as_array() else {
            self.has_unknown = true;
            return;
        };
        for loc in list {
            match loc.get("path") {
                Some(Value::String(p)) if !p.trim().is_empty() => self.push_single(p),
                _ => self.has_unknown = true,
            }
        }
    }

    fn collect_content(&mut self, content: Option<&Value>) {
        let Some(content) = content else {
            return;
        };
        if content.is_null() {
            return;
        }
        let Some(list) = content.as_array() else {
            self.has_unknown = true;
            return;
        };
        for entry in list {
            let entry_type = entry.get("type").and_then(Value::as_str);
            if matches!(entry_type, Some("content" | "terminal")) {
                continue;
            }
            if entry_type != Some("diff") {
                self.has_unknown = true;
                continue;
            }
            let has_changes = entry.get("changes").is_some_and(|v| !v.is_null());
            // Read BOTH `entry.path` AND `changes[*]` (matching policy.rs:117-121).
            if let Some(p_val) = entry.get("path").filter(|v| !v.is_null()) {
                match p_val.as_str() {
                    Some(p) if !p.trim().is_empty() => self.push_single(p),
                    _ => self.has_unknown = true,
                }
            } else if !has_changes {
                self.has_unknown = true;
            }
            if let Some(changes_val) = entry.get("changes").filter(|v| !v.is_null()) {
                let Some(changes) = changes_val.as_array() else {
                    self.has_unknown = true;
                    continue;
                };
                for change in changes {
                    match change.get("operation").and_then(Value::as_str) {
                        Some("move") => {
                            match (
                                change.get("oldPath").and_then(Value::as_str),
                                change.get("path").and_then(Value::as_str),
                            ) {
                                (Some(old), Some(new))
                                    if !old.trim().is_empty() && !new.trim().is_empty() =>
                                {
                                    self.push_move(old, new);
                                }
                                _ => self.has_unknown = true,
                            }
                        }
                        Some("add" | "delete" | "modify" | "copy") => {
                            match change.get("path").and_then(Value::as_str) {
                                Some(p) if !p.trim().is_empty() => self.push_single(p),
                                _ => self.has_unknown = true,
                            }
                        }
                        _ => self.has_unknown = true,
                    }
                }
            }
        }
    }

    fn collect_move_endpoint<'a>(
        &mut self,
        map: &'a Map<String, Value>,
        keys: &[&str],
    ) -> Option<&'a str> {
        let mut chosen: Option<&'a str> = None;
        for &k in keys {
            if let Some(v) = map.get(k).filter(|v| !v.is_null()) {
                match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(s) => {
                        if chosen.is_none() {
                            chosen = Some(s);
                        } else if chosen != Some(s) {
                            self.push_single(s);
                        }
                    }
                    None => self.has_unknown = true,
                }
            }
        }
        chosen
    }

    fn collect_path_value(&mut self, value: &Value) {
        match value {
            Value::String(s) if !s.trim().is_empty() => self.push_single(s),
            Value::Array(items) if !items.is_empty() => {
                for item in items {
                    match item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(s) => self.push_single(s),
                        None => self.has_unknown = true,
                    }
                }
            }
            _ => self.has_unknown = true,
        }
    }

    fn collect_raw_input(&mut self, input: Option<&Value>) {
        self.collect_raw_input_object(input, true);
    }

    fn collect_raw_input_object(&mut self, input: Option<&Value>, allow_nested: bool) {
        let Some(map) = input.and_then(Value::as_object) else {
            return;
        };
        let move_src = self.collect_move_endpoint(map, MOVE_SOURCE_KEYS);
        let move_dst = self.collect_move_endpoint(map, MOVE_DEST_KEYS);
        match (move_src, move_dst) {
            (Some(src), Some(dst)) => self.push_move(src, dst),
            (Some(src), None) => self.push_single(src),
            (None, Some(dst)) => self.push_single(dst),
            (None, None) => {}
        }

        for &k in SINGLE_PATH_KEYS.iter().chain(ARRAY_PATH_KEYS.iter()) {
            if let Some(v) = map.get(k).filter(|v| !v.is_null()) {
                self.collect_path_value(v);
            }
        }

        // Also inspect nested MCP argument objects (e.g. `arguments`, `Arguments`, `args`,
        // `tool_input`) one level deep so MCP file-change approvals expose real target paths.
        if allow_nested {
            for key in ["arguments", "Arguments", "args", "tool_input"] {
                if let Some(nested) = map.get(key).filter(|v| v.is_object()) {
                    self.collect_raw_input_object(Some(nested), false);
                }
            }
        }
    }

    fn merge_changed_paths(&mut self, changed: Option<&ChangedPaths>) {
        match changed {
            Some(ChangedPaths::Known(paths)) => {
                for p in paths {
                    self.push_single(p);
                }
            }
            Some(ChangedPaths::Unknown) => {
                self.has_unknown = true;
            }
            None => {}
        }
    }
}

pub(super) fn collect_all_paths(
    tool_call: &Value,
    recorded: Option<&RecordedApprovalSnapshot>,
    tracked_tool: Option<&crate::items::ToolState>,
    unread: bool,
) -> ExtractedPaths {
    let mut out = ExtractedPaths {
        has_unknown: unread,
        ..Default::default()
    };
    out.collect_locations(tool_call.get("locations"));
    out.collect_content(tool_call.get("content"));
    out.collect_raw_input(tool_call.get("rawInput"));

    if let Some(rec) = recorded {
        out.collect_locations(rec.locations.as_ref());
        out.collect_content(rec.content.as_ref());
        out.collect_raw_input(rec.raw_input.as_ref());
        out.merge_changed_paths(rec.changed_paths.as_ref());
    }

    if let Some(tool) = tracked_tool {
        out.collect_locations(tool.locations.as_ref());
        out.collect_content(tool.content.as_ref());
        out.collect_raw_input(tool.raw_input.as_ref());
        out.merge_changed_paths(tool.changed_paths.as_ref());
    }

    let direct_changed = changed_paths_of_tool_call(tool_call);
    out.merge_changed_paths(Some(&direct_changed));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn move_pair_endpoints_are_deduplicated_against_changed_paths() {
        let tool_call = json!({
            "kind": "move",
            "content": [{
                "type": "diff",
                "changes": [{"operation": "move", "oldPath": "a.rs", "path": "b.rs"}]
            }]
        });
        let extracted = collect_all_paths(&tool_call, None, None, false);
        assert_eq!(extracted.entries, vec!["a.rs -> b.rs"]);
        assert!(!extracted.has_unknown);
    }
}
