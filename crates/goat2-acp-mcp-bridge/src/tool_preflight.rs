//! Checks the arguments of a tools/call against the schema its server listed, before the call leaves.
//!
//! A call the server is certain to refuse costs a round trip, an approval, and sometimes the start of the server. The
//! check covers what the schema says at its top level: required names, and names it does not know when it takes no
//! others. Values stay the server's business. A tool nobody listed is not checked.
//!
//! Pure JSON: the host's MCP gateway, the stdio bridge and the lazy-stdio proxy share it.

use crate::tool_arg_repair::{
    DeclaredKeyPaths, RepairError, ToolCallSanitizeReport, sanitize_tools_call_message,
};
use crate::tool_catalog::{self, composes};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};

/// JSON-RPC code of a refused call.
pub const INVALID_PARAMS: i64 = -32602;
/// Keys some agents add to a call for GOAT's own display and routing. A tool gets one only when it declares it.
pub const INTERNAL_ARGUMENTS: [&str; 2] = ["toolSummary", "tool_summary"];
/// `_meta` key of a listed tool whose undeclared arguments are refused although its schema allows them.
pub const STRICT_ARGUMENTS_META_KEY: &str = "goat2/strictArguments";

/// Tools and argument names one [ToolIndex] remembers. A tool beyond them is not checked.
const MAX_TOOLS: usize = 4096;
const MAX_ARGUMENT_NAMES: usize = 512;
/// All names of one index together.
const MAX_NAME_BYTES: usize = 8 * 1024 * 1024;
/// Names of a refusal, and characters of one name.
const MAX_SHOWN: usize = 16;
const MAX_SHOWN_CHARS: usize = 64;

/// What the arguments of one listed tool must look like.
#[derive(Debug, Clone, Default, PartialEq)]
struct Contract {
    declared: BTreeSet<String>,
    declared_paths: DeclaredKeyPaths,
    required: Vec<String>,
    /// Refuses names it does not declare.
    strict: bool,
    /// The server says that a second call changes nothing more.
    repeatable: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Listed {
    Tool(Contract),
    Quarantined,
}

impl Listed {
    /// Bytes of the names in it.
    fn size(&self) -> usize {
        match self {
            Self::Tool(c) => {
                c.declared
                    .iter()
                    .chain(&c.required)
                    .map(String::len)
                    .sum::<usize>()
                    + c.declared_paths.byte_size()
            }
            Self::Quarantined => 0,
        }
    }
}

/// The tools a server listed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolIndex {
    tools: HashMap<String, Listed>,
    name_bytes: usize,
}

/// Why a call does not leave.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// `arguments` is there and is no object.
    NotAnObject { tool: String },
    Arguments {
        tool: String,
        missing: Vec<String>,
        /// Name, and the declared name it probably means.
        unknown: Vec<(String, Option<String>)>,
    },
    /// GOAT left the tool out of the list ([tool_catalog::quarantine_malformed]).
    Quarantined { tool: String },
}

impl ToolIndex {
    /// Takes one page of full tools/list entries. The first page starts the list anew.
    pub fn note_page(&mut self, result: &Value, first_page: bool) {
        if first_page {
            self.clear();
        }
        let tools = result.get("tools").and_then(Value::as_array);
        for tool in tools.into_iter().flatten() {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                self.insert(name, contract(tool).map(Listed::Tool));
            }
        }
    }

    /// Takes the names of tools left out of that page.
    pub fn note_quarantined<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        for name in names {
            self.insert(name, Some(Listed::Quarantined));
        }
    }

    fn insert(&mut self, name: &str, listed: Option<Listed>) {
        if let Some(before) = self.tools.remove(name) {
            self.name_bytes -= name.len() + before.size();
        }
        let Some(listed) = listed else { return };
        let size = name.len() + listed.size();
        if self.tools.len() < MAX_TOOLS && self.name_bytes + size <= MAX_NAME_BYTES {
            self.name_bytes += size;
            self.tools.insert(name.to_owned(), listed);
        }
    }

    /// The server's list changed and the new one is not known yet.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn contract(&self, tool: &str) -> Option<&Contract> {
        match self.tools.get(tool)? {
            Listed::Tool(contract) => Some(contract),
            Listed::Quarantined => None,
        }
    }

    /// Declared schema paths for `tool`, if listed.
    pub fn declared_paths(&self, tool: &str) -> Option<&DeclaredKeyPaths> {
        self.contract(tool).map(|c| &c.declared_paths)
    }

    /// Repairs stringified LLM `tools/call` arguments (fail-closed on duplicate keys or ambiguous
    /// tails) and strips stray nested routing wrapper keys (`namespace`, `toolName`) not declared
    /// in the tool's `inputSchema`.
    pub fn sanitize_tool_call(
        &self,
        message: &mut Value,
    ) -> Result<Vec<ToolCallSanitizeReport>, RepairError> {
        if let Value::Array(items) = message {
            let mut reports = Vec::new();
            for item in items {
                reports.extend(self.sanitize_tool_call(item)?);
            }
            return Ok(reports);
        }
        let declared = called(message)
            .and_then(|(tool, _)| self.contract(tool))
            .map(|c| &c.declared_paths);
        let report = sanitize_tools_call_message(message, declared)?;
        Ok(if report.modified {
            vec![report]
        } else {
            Vec::new()
        })
    }

    /// Repairs stringified LLM `tools/call` arguments while preserving schema-declared keys
    /// (used when the gateway owns full schema checking and internal-key stripping).
    pub fn sanitize_stringified_tool_calls(
        &self,
        message: &mut Value,
    ) -> Result<Vec<ToolCallSanitizeReport>, RepairError> {
        if let Value::Array(items) = message {
            let mut reports = Vec::new();
            for item in items {
                reports.extend(self.sanitize_stringified_tool_calls(item)?);
            }
            return Ok(reports);
        }
        if !message
            .pointer("/params/arguments")
            .is_some_and(Value::is_string)
        {
            return Ok(Vec::new());
        }
        let declared = called(message)
            .and_then(|(tool, _)| self.contract(tool))
            .map(|c| &c.declared_paths);
        let report = sanitize_tools_call_message(message, declared)?;
        Ok(if report.modified {
            vec![report]
        } else {
            Vec::new()
        })
    }

    /// Takes [INTERNAL_ARGUMENTS] the tool does not declare out of the tools/call messages in message. Whether it
    /// changed.
    pub fn strip_internal(&self, message: &mut Value) -> bool {
        if let Value::Array(items) = message {
            let stripped = items.iter_mut().map(|item| self.strip_internal(item));
            return stripped.fold(false, |any, one| any | one);
        }
        let Some((tool, _)) = called(message) else {
            return false;
        };
        let declared = self.contract(tool).map(|c| &c.declared);
        let foreign: Vec<&str> = INTERNAL_ARGUMENTS
            .into_iter()
            .filter(|key| declared.is_none_or(|names| !names.contains(*key)))
            .collect();
        let Some(arguments) = message
            .pointer_mut("/params/arguments")
            .and_then(Value::as_object_mut)
        else {
            return false;
        };
        let before = arguments.len();
        arguments.retain(|key, _| !foreign.contains(&key.as_str()));
        arguments.len() != before
    }

    /// Whether the call may leave. Every message that is no tools/call may.
    pub fn check(&self, message: &Value) -> Result<(), Refusal> {
        let Some((tool, arguments)) = called(message) else {
            return Ok(());
        };
        let shown = || shown(tool);
        let contract = match self.tools.get(tool) {
            Some(Listed::Tool(contract)) => contract,
            Some(Listed::Quarantined) => return Err(Refusal::Quarantined { tool: shown() }),
            None => return Ok(()),
        };
        let none = Map::new();
        let given = match arguments {
            None | Some(Value::Null) => &none,
            Some(Value::Object(given)) => given,
            Some(_) => return Err(Refusal::NotAnObject { tool: shown() }),
        };
        let missing: Vec<String> = contract
            .required
            .iter()
            .filter(|name| !given.contains_key(*name))
            .take(MAX_SHOWN)
            .map(|name| self::shown(name))
            .collect();
        let unknown: Vec<(String, Option<String>)> = given
            .keys()
            .filter(|name| contract.strict && !contract.declared.contains(*name))
            .take(MAX_SHOWN)
            .map(|name| {
                let meant = closest(name, &contract.declared).map(self::shown);
                (self::shown(name), meant)
            })
            .collect();
        if missing.is_empty() && unknown.is_empty() {
            return Ok(());
        }
        Err(Refusal::Arguments {
            tool: shown(),
            missing,
            unknown,
        })
    }

    /// Whether message holds a tools/call that may change something, so that a second one could change it twice.
    pub fn changes_something(&self, message: &Value) -> bool {
        match message {
            Value::Array(items) => items.iter().any(|item| self.changes_something(item)),
            _ => {
                message.get("method").and_then(Value::as_str) == Some("tools/call")
                    && !called(message)
                        .and_then(|(tool, _)| self.contract(tool))
                        .is_some_and(|contract| contract.repeatable)
            }
        }
    }
}

/// Tool name and arguments of a tools/call message.
fn called(message: &Value) -> Option<(&str, Option<&Value>)> {
    if message.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let params = message.get("params")?;
    Some((params.get("name")?.as_str()?, params.get("arguments")))
}

/// None for a tool with more names than are worth keeping: it is not checked.
fn contract(tool: &Value) -> Option<Contract> {
    let hint = |name: &str| tool.pointer(&format!("/annotations/{name}")) == Some(&json!(true));
    let mut out = Contract {
        repeatable: hint("readOnlyHint") || hint("idempotentHint"),
        ..Contract::default()
    };
    let Some(schema) = tool.get("inputSchema").and_then(Value::as_object) else {
        return Some(out);
    };
    let properties = schema.get("properties").and_then(Value::as_object);
    let required = schema.get("required").and_then(Value::as_array);
    if properties.map_or(0, Map::len) > MAX_ARGUMENT_NAMES
        || required.map_or(0, Vec::len) > MAX_ARGUMENT_NAMES
    {
        return None;
    }
    out.declared = properties
        .into_iter()
        .flatten()
        .map(|(k, _)| k.clone())
        .collect();
    if let Some(schema_val) = tool.get("inputSchema") {
        out.declared_paths = DeclaredKeyPaths::from_input_schema(schema_val);
    }
    // Beside a $ref older schemas ignore every other key.
    if !schema.contains_key("$ref") {
        let names = required.into_iter().flatten().filter_map(Value::as_str);
        out.required = names.map(str::to_owned).collect();
    }
    let annotated = tool
        .get("_meta")
        .and_then(|meta| meta.get(STRICT_ARGUMENTS_META_KEY))
        == Some(&json!(true));
    let closed = schema.get("additionalProperties") == Some(&json!(false));
    // Names can also come from a composition or a pattern, which only the server evaluates.
    out.strict =
        (closed || annotated) && !composes(schema) && !schema.contains_key("patternProperties");
    Some(out)
}

/// name without what people and models vary: case, - and _.
fn loose(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '-' | '_'))
        .flat_map(char::to_lowercase)
        .take(MAX_SHOWN_CHARS)
        .collect()
}

/// The declared name that name most likely means, None when none is near.
fn closest<'a>(name: &str, declared: &'a BTreeSet<String>) -> Option<&'a str> {
    let wanted = loose(name);
    if wanted.is_empty() {
        return None;
    }
    let near = wanted.chars().count() / 3;
    declared
        .iter()
        .map(|candidate| (edits(&wanted, &loose(candidate)), candidate))
        .filter(|(distance, _)| *distance <= near)
        .min()
        .map(|(_, candidate)| candidate.as_str())
}

/// Insertions, deletions and replacements between two short names.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let replaced = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

/// A name someone else chose, short and without characters that act on a terminal or reorder text.
pub(crate) fn shown(name: &str) -> String {
    name.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .take(MAX_SHOWN_CHARS)
        .collect()
}

impl Refusal {
    pub fn message(&self) -> String {
        let list = |names: &[String]| {
            let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
            quoted.join(", ")
        };
        match self {
            Self::NotAnObject { tool } => {
                format!("The arguments of '{tool}' must be a JSON object. Nothing was sent.")
            }
            Self::Quarantined { tool } => format!(
                "The tool '{tool}' is left out: its input schema requires an argument it does not define. Nothing was sent."
            ),
            Self::Arguments {
                tool,
                missing,
                unknown,
            } => {
                let mut out = format!("Wrong arguments for '{tool}'.");
                if !missing.is_empty() {
                    out.push_str(&format!(" Missing: {}.", list(missing)));
                }
                if !unknown.is_empty() {
                    let named: Vec<String> = unknown
                        .iter()
                        .map(|(name, meant)| match meant {
                            Some(meant) => format!("'{name}' (did you mean '{meant}'?)"),
                            None => format!("'{name}'"),
                        })
                        .collect();
                    out.push_str(&format!(" Not an argument: {}.", named.join(", ")));
                }
                out.push_str(" Nothing was sent.");
                out
            }
        }
    }

    fn data(&self) -> Value {
        match self {
            Self::NotAnObject { tool } => {
                json!({"reason": "invalid_arguments", "tool": tool, "nothingSent": true})
            }
            Self::Quarantined { tool } => {
                json!({"reason": "tool_quarantined", "tool": tool, "nothingSent": true})
            }
            Self::Arguments {
                tool,
                missing,
                unknown,
            } => {
                let unknown: Vec<Value> = unknown
                    .iter()
                    .map(|(name, meant)| match meant {
                        Some(meant) => json!({"name": name, "didYouMean": meant}),
                        None => json!({"name": name}),
                    })
                    .collect();
                json!({"reason": "invalid_arguments", "tool": tool, "missing": missing, "unknown": unknown, "nothingSent": true})
            }
        }
    }

    /// The JSON-RPC error that answers the call.
    pub fn answer(&self, id: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "error": {
            "code": INVALID_PARAMS, "message": self.message(), "data": self.data()}})
    }
}

/// One tools/list result on its way in: malformed tools leave it, and index learns the rest in full. Returns the
/// tools that were left out.
pub fn ingest_page(
    index: &mut ToolIndex,
    result: &mut Value,
    first_page: bool,
) -> Vec<tool_catalog::Quarantined> {
    let out = tool_catalog::quarantine_malformed(result);
    index.note_page(result, first_page);
    index.note_quarantined(out.iter().map(|q| q.name.as_str()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(tools: Value) -> ToolIndex {
        let mut index = ToolIndex::default();
        ingest_page(&mut index, &mut json!({"tools": tools}), true);
        index
    }

    fn call(name: &str, arguments: Value) -> Value {
        json!({"method": "tools/call", "params": {"name": name, "arguments": arguments}})
    }

    fn strict(properties: Value) -> ToolIndex {
        index(json!([{"name": "t", "inputSchema": {
            "type": "object", "additionalProperties": false, "properties": properties}}]))
    }

    #[test]
    fn suggestions_ignore_case_and_separators_and_stop_at_a_distance() {
        let index = strict(json!({"threadId": {}, "client_request_id": {}, "q": {}}));
        for (given, meant) in [
            ("thread_id", Some("threadId")),
            ("THREAD-ID", Some("threadId")),
            ("clientRequestId", Some("client_request_id")),
            ("treadId", Some("threadId")),
            ("colour", None),
            ("x", None),
            ("__", None),
        ] {
            let Err(Refusal::Arguments { unknown, .. }) =
                index.check(&call("t", json!({given: 1})))
            else {
                panic!("{given} passed");
            };
            assert_eq!(unknown, [(given.to_owned(), meant.map(str::to_owned))]);
        }
        assert_eq!(edits("kitten", "sitting"), 3);
    }

    #[test]
    fn only_a_closed_plain_schema_or_the_annotation_refuses_unknown_names() {
        for (tool, refused) in [
            (
                json!({"inputSchema": {"additionalProperties": false}}),
                true,
            ),
            (
                json!({"inputSchema": {"additionalProperties": true}}),
                false,
            ),
            (json!({"inputSchema": {}}), false),
            (
                json!({"inputSchema": {}, "_meta": {STRICT_ARGUMENTS_META_KEY: true}}),
                true,
            ),
            (
                json!({"inputSchema": {"additionalProperties": false, "patternProperties": {"^x": {}}}}),
                false,
            ),
            (
                json!({"inputSchema": {"additionalProperties": false, "allOf": [{"properties": {"x": {}}}]}}),
                false,
            ),
            (
                json!({"inputSchema": {"additionalProperties": false, "$ref": "#/$defs/a"}}),
                false,
            ),
        ] {
            let mut tool = tool;
            tool["name"] = json!("t");
            let checked = index(json!([tool])).check(&call("t", json!({"x": 1})));
            assert_eq!(checked.is_err(), refused, "{tool}");
        }
    }

    #[test]
    fn null_counts_as_given_and_no_arguments_as_none() {
        let index = index(
            json!([{"name": "t", "inputSchema": {"properties": {"a": {}}, "required": ["a"]}}]),
        );
        assert_eq!(index.check(&call("t", json!({"a": null}))), Ok(()));
        assert!(index.check(&call("t", Value::Null)).is_err());
        assert!(matches!(
            index.check(&call("t", json!([1]))),
            Err(Refusal::NotAnObject { .. })
        ));
        assert_eq!(index.check(&call("unlisted", json!([1]))), Ok(()));
        assert_eq!(index.check(&json!({"method": "tools/list"})), Ok(()));
    }

    #[test]
    fn a_new_first_page_forgets_the_old_list_and_later_pages_add_to_it() {
        let page = |name: &str| json!({"tools": [{"name": name, "inputSchema": {"properties": {"a": {}}, "required": ["a"]}}]});
        let mut index = ToolIndex::default();
        index.note_page(&page("one"), true);
        index.note_page(&page("two"), false);
        assert!(index.check(&call("one", json!({}))).is_err());
        assert!(index.check(&call("two", json!({}))).is_err());
        index.note_page(&page("three"), true);
        assert_eq!(index.check(&call("one", json!({}))), Ok(()));
        index.clear();
        assert_eq!(index.check(&call("three", json!({}))), Ok(()));
    }

    #[test]
    fn a_huge_list_is_kept_only_in_part() {
        let mut index = ToolIndex::default();
        for n in 0..12 {
            let schema = json!({"properties": {"n".repeat(1024 * 1024): {}}, "required": ["a"]});
            let page = json!({"tools": [{"name": format!("t{n}"), "inputSchema": schema}]});
            index.note_page(&page, false);
            index.note_page(&page, false);
        }
        assert!(index.name_bytes <= MAX_NAME_BYTES);
        assert!(index.check(&call("t0", json!({}))).is_err());
        assert_eq!(index.check(&call("t11", json!({}))), Ok(()), "not checked");
    }

    #[test]
    fn names_in_a_refusal_are_short_and_plain() {
        let index = strict(json!({}));
        let long = format!("\u{1b}[31m\u{202e}{}", "k".repeat(500));
        let refusal = index.check(&call("t", json!({long: 1}))).unwrap_err();
        let answer = refusal.answer(json!(1)).to_string();
        assert!(answer.len() < 400, "{answer}");
        assert!(!answer.contains("\\u001b") && !answer.contains('\u{202e}'));
    }

    #[test]
    fn an_internal_key_stays_only_with_a_tool_that_declares_it() {
        let index = index(json!([
            {"name": "own", "inputSchema": {"properties": {"toolSummary": {}}}},
            {"name": "nested", "inputSchema": {"properties": {"a": {"properties": {"toolSummary": {}}}}}}
        ]));
        for (name, stays) in [("own", true), ("nested", false), ("unlisted", false)] {
            let mut message = call(
                name,
                json!({"toolSummary": "s", "a": {"toolSummary": "deep"}}),
            );
            assert_eq!(index.strip_internal(&mut message), !stays, "{name}");
            let left = &message["params"]["arguments"];
            assert_eq!(left.get("toolSummary").is_some(), stays, "{name}");
            assert_eq!(
                left["a"]["toolSummary"], "deep",
                "only the top level is GOAT's"
            );
        }
    }

    #[test]
    fn only_a_tool_the_server_calls_repeatable_changes_nothing() {
        let index = index(json!([
            {"name": "reads", "annotations": {"readOnlyHint": true}},
            {"name": "sets", "annotations": {"idempotentHint": true}},
            {"name": "pays", "annotations": {"readOnlyHint": false}}
        ]));
        for (message, changes) in [
            (call("reads", json!({})), false),
            (call("sets", json!({})), false),
            (call("pays", json!({})), true),
            (call("unlisted", json!({})), true),
            (json!({"method": "tools/call"}), true),
            (json!({"method": "tools/list"}), false),
            (
                json!([call("reads", json!({})), call("pays", json!({}))]),
                true,
            ),
        ] {
            assert_eq!(index.changes_something(&message), changes, "{message}");
        }
    }
}
