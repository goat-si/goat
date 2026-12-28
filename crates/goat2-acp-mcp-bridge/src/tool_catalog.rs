//! Short tool lists for external MCP servers with many tools.
//!
//! A server with more than [SHORT_LIST_OVER] tools (or a paged list) puts every description and input schema into the
//! model's prompt. The short form keeps each tool under its own name with a cut description and the names and simple
//! types of its arguments, and adds one read-only tool, [DESCRIBE_TOOL], that returns full entries by name or search.
//! Names never change: allowlists, approval tiers and send rules match exact names. A short schema accepts everything the
//! full one accepts, so a call made from it goes to the server unchanged.
//!
//! Pure JSON: the host's MCP gateway and the lazy-stdio proxy share it.

use serde_json::{Map, Value, json};

/// Lists of at most this many tools stay as the server sent them.
pub const SHORT_LIST_OVER: usize = 12;
/// The tool GOAT adds to a short list.
pub const DESCRIBE_TOOL: &str = "goat_describe_tools";
/// Most pages read for one [DESCRIBE_TOOL] call.
pub const MAX_DESCRIBE_PAGES: usize = 10;
/// Most tools one [DESCRIBE_TOOL] call returns.
pub const MAX_DESCRIBED: usize = 10;

const MAX_DESCRIPTION_CHARS: usize = 160;
const MAX_LISTED_ARGUMENTS: usize = 16;
const MAX_LISTED_ENUM_BYTES: usize = 200;
const MAX_ANSWER_BYTES: usize = 64 * 1024;
const MAX_NAMES_LISTED: usize = 50;

/// What [shorten_page] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortened {
    /// Few tools, or the short form would not be smaller: unchanged.
    No,
    Yes,
    /// The server has a tool called [DESCRIBE_TOOL] itself: unchanged, and calls of that name are the server's.
    NameTaken,
}

/// Shortens one tools/list result in place. first_page: the request had no cursor.
pub fn shorten_page(result: &mut Value, first_page: bool) -> Shortened {
    let paged = !first_page || next_cursor(result).is_some();
    let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) else {
        return Shortened::No;
    };
    if tools.iter().any(|t| name_of(t) == Some(DESCRIBE_TOOL)) {
        return Shortened::NameTaken;
    }
    if tools.len() <= SHORT_LIST_OVER && !paged {
        return Shortened::No;
    }
    let mut short: Vec<Value> = tools.iter().map(short_tool).collect();
    if first_page {
        short.push(describe_tool());
    }
    let size = |list: &[Value]| list.iter().map(|t| t.to_string().len()).sum::<usize>();
    // The pages of one list have one form, whatever a single page saves.
    if !paged && size(&short) >= size(tools) {
        return Shortened::No;
    }
    *tools = short;
    Shortened::Yes
}

/// The cursor of the page after this tools/list result.
pub fn next_cursor(result: &Value) -> Option<&str> {
    result
        .get("nextCursor")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
}

fn name_of(tool: &Value) -> Option<&str> {
    tool.get("name").and_then(Value::as_str)
}

/// A tool [quarantine_malformed] left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quarantined {
    pub name: String,
    /// The required arguments its schema does not define.
    pub undefined: Vec<String>,
}

impl Quarantined {
    /// Names fit for a log line.
    pub fn details(&self) -> Value {
        let shown = crate::tool_preflight::shown;
        let undefined: Vec<String> = self.undefined.iter().take(8).map(|n| shown(n)).collect();
        json!({"state": "tool_quarantined", "tool": shown(&self.name), "undefinedRequired": undefined})
    }
}

/// Takes the tools out of one tools/list result whose input schema requires an argument it does not define. Model
/// APIs refuse a whole request for one such schema, so it would cost the session every other tool.
pub fn quarantine_malformed(result: &mut Value) -> Vec<Quarantined> {
    let mut out = Vec::new();
    if let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) {
        tools.retain(|tool| {
            let undefined = undefined_required(tool.get("inputSchema"));
            let Some(name) = name_of(tool).filter(|_| !undefined.is_empty()) else {
                return true;
            };
            out.push(Quarantined {
                name: name.to_owned(),
                undefined,
            });
            false
        });
    }
    out
}

/// Whether other schemas take part in this one, so that its own properties do not tell the whole.
pub(crate) fn composes(schema: &Map<String, Value>) -> bool {
    ["$ref", "allOf", "anyOf", "oneOf"]
        .iter()
        .any(|key| schema.contains_key(*key))
}

/// What a plain object schema requires and does not define at its top level.
fn undefined_required(schema: Option<&Value>) -> Vec<String> {
    let Some(schema) = schema.and_then(Value::as_object) else {
        return Vec::new();
    };
    if schema.get("type") != Some(&json!("object"))
        || composes(schema)
        || schema.get("additionalProperties") == Some(&json!(true))
    {
        return Vec::new();
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    let defined = |name: &str| {
        properties
            .and_then(|all| all.get(name))
            .is_some_and(|property| !property.is_null())
    };
    let required = schema.get("required").and_then(Value::as_array);
    required
        .into_iter()
        .flatten()
        .filter(|name| !name.as_str().is_some_and(defined))
        .map(|name| {
            name.as_str()
                .map_or_else(|| name.to_string(), str::to_owned)
        })
        .collect()
}

fn describe_tool() -> Value {
    json!({
        "name": DESCRIBE_TOOL,
        "description": "Added by GOAT. The other tools of this server are listed in a short form. Returns their full description and input schema: pass names (up to 10) or a query. Call it before a tool whose arguments are not clear.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "names": {"type": "array", "items": {"type": "string"}},
                "query": {"type": "string"}
            }
        },
        "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false}
    })
}

fn short_tool(tool: &Value) -> Value {
    let Some(fields) = tool.as_object() else {
        return tool.clone();
    };
    let mut out = Map::new();
    for (key, value) in fields {
        let kept = match key.as_str() {
            "outputSchema" | "icons" => continue,
            "description" => value
                .as_str()
                .map_or(value.clone(), |d| json!(short_text(d))),
            "inputSchema" => short_schema(value),
            _ => value.clone(),
        };
        out.insert(key.clone(), kept);
    }
    let short = Value::Object(out);
    if short.to_string().len() < tool.to_string().len() {
        short
    } else {
        tool.clone()
    }
}

/// One line of at most [MAX_DESCRIPTION_CHARS] characters.
fn short_text(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_DESCRIPTION_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_DESCRIPTION_CHARS - 1).collect();
    if let Some(space) = cut.rfind(' ') {
        cut.truncate(space);
    }
    cut.push('\u{2026}');
    cut
}

/// The names and simple types of the arguments. It only leaves constraints out, so it never refuses what schema accepts.
fn short_schema(schema: &Value) -> Value {
    let Some(fields) = schema.as_object() else {
        return schema.clone();
    };
    let mut out = Map::from_iter([("type".to_owned(), json!("object"))]);
    let required: Vec<&str> = fields
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if let Some(all) = fields.get("properties").and_then(Value::as_object) {
        let optional = all.keys().map(String::as_str);
        let mut listed = Map::new();
        for name in required.iter().copied().chain(
            optional
                .filter(|k| !required.contains(k))
                .take(MAX_LISTED_ARGUMENTS),
        ) {
            if let Some(argument) = all.get(name) {
                listed.insert(name.to_owned(), short_argument(argument));
            }
        }
        out.insert("properties".to_owned(), Value::Object(listed));
    }
    if !required.is_empty() {
        out.insert("required".to_owned(), json!(required));
    }
    Value::Object(out)
}

fn short_argument(argument: &Value) -> Value {
    let mut out = Map::new();
    if let Some(kind) = argument.get("type") {
        out.insert("type".to_owned(), kind.clone());
        // Some model APIs refuse an array without items.
        if kind == "array" {
            let item = argument.pointer("/items/type").filter(|t| t.is_string());
            out.insert(
                "items".to_owned(),
                item.map_or(json!({}), |t| json!({"type": t})),
            );
        }
    }
    if let Some(choices) = argument.get("enum")
        && choices.to_string().len() <= MAX_LISTED_ENUM_BYTES
    {
        out.insert("enum".to_owned(), choices.clone());
    }
    Value::Object(out)
}

/// One [DESCRIBE_TOOL] call: what was asked, and the matches of the pages read so far.
#[derive(Debug, Clone, PartialEq)]
pub struct DescribeCall {
    names: Vec<String>,
    words: Vec<String>,
    /// (rank, tool), a lower rank first.
    found: Vec<(usize, Value)>,
    listed: Vec<String>,
    pages: usize,
}

impl DescribeCall {
    /// Reads the arguments of the call. Without a name or a query the answer lists the tool names.
    pub fn new(arguments: Option<&Value>) -> Self {
        let names = arguments
            .and_then(|a| a.get("names"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(MAX_DESCRIBED)
            .map(str::to_owned)
            .collect();
        let words = arguments
            .and_then(|a| a.get("query"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .take(MAX_DESCRIBED)
            .map(str::to_owned)
            .collect();
        Self {
            names,
            words,
            found: Vec::new(),
            listed: Vec::new(),
            pages: 0,
        }
    }

    /// Takes one full tools/list result and returns the cursor of the page that is still needed.
    pub fn add_page(&mut self, result: &Value) -> Option<String> {
        self.pages += 1;
        for tool in result
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(name) = name_of(tool) else { continue };
            self.listed.push(name.to_owned());
            if let Some(rank) = self.rank(name, tool) {
                self.found.push((rank, tool.clone()));
            }
        }
        let all_named = self.words.is_empty()
            && !self.names.is_empty()
            && self.names.iter().all(|n| self.listed.contains(n));
        next_cursor(result)
            .filter(|_| !all_named && self.pages < MAX_DESCRIBE_PAGES)
            .map(str::to_owned)
    }

    fn rank(&self, name: &str, tool: &Value) -> Option<usize> {
        if let Some(at) = self.names.iter().position(|n| n == name) {
            return Some(at);
        }
        if self.words.is_empty() {
            return None;
        }
        let description = tool.get("description").and_then(Value::as_str);
        let (name, description) = (
            name.to_lowercase(),
            description.unwrap_or_default().to_lowercase(),
        );
        let score: usize = self
            .words
            .iter()
            .map(|w| 3 * usize::from(name.contains(w)) + usize::from(description.contains(w)))
            .sum();
        let best = 4 * self.words.len();
        (score > 0).then(|| MAX_DESCRIBED + best - score)
    }

    /// The tools/call result: a JSON text with the full entries.
    pub fn finish(mut self) -> Value {
        self.found
            .sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| name_of(x).cmp(&name_of(y))));
        let matched = self.found.len();
        let mut tools = Vec::new();
        let mut more = Vec::new();
        let mut size = 0;
        for (_, tool) in self.found {
            let bytes = tool.to_string().len();
            if tools.len() < MAX_DESCRIBED && size + bytes <= MAX_ANSWER_BYTES {
                size += bytes;
                tools.push(tool);
            } else if let Some(name) = name_of(&tool) {
                more.push(name.to_owned());
            }
        }
        let mut answer = json!({"tools": tools, "matched": matched, "total": self.listed.len()});
        if !more.is_empty() {
            more.truncate(MAX_NAMES_LISTED);
            answer["notShown"] = json!(more);
        }
        let unknown: Vec<&String> = self
            .names
            .iter()
            .filter(|n| !self.listed.contains(n))
            .collect();
        if !unknown.is_empty() {
            answer["unknown"] = json!(unknown);
        }
        if matched == 0 {
            self.listed.truncate(MAX_NAMES_LISTED);
            answer["names"] = json!(self.listed);
        }
        json!({"content": [{"type": "text", "text": answer.to_string()}], "isError": false})
    }
}

/// The [DescribeCall] of a tools/call request for [DESCRIBE_TOOL], None for every other message.
pub fn describe_call(message: &Value) -> Option<DescribeCall> {
    let params = message.get("params")?;
    (message.get("method").and_then(Value::as_str) == Some("tools/call")
        && params.get("name").and_then(Value::as_str) == Some(DESCRIBE_TOOL))
    .then(|| DescribeCall::new(params.get("arguments")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(n: usize) -> Value {
        json!({
            "name": format!("tool_{n:02}"),
            "title": "A tool",
            "description": format!("Does thing {n}.\n{}", "Long words about it. ".repeat(20)),
            "inputSchema": {
                "$schema": "http://json-schema.org/draft-07/schema#",
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": {"type": "string", "description": "x".repeat(300), "pattern": "^[a-z]+$"},
                    "kind": {"type": "string", "enum": ["a", "b"], "description": "y".repeat(100)},
                    "tags": {"type": "array", "items": {"type": "string", "maxLength": 3}},
                    "where": {"anyOf": [{"type": "string"}, {"type": "null"}]}
                },
                "required": ["id"]
            },
            "outputSchema": {"type": "object"},
            "annotations": {"readOnlyHint": true},
            "execution": {"taskSupport": "optional"},
            "_meta": {"ui": {"resourceUri": "ui://x"}}
        })
    }

    fn list(n: usize) -> Value {
        json!({"tools": (0..n).map(tool).collect::<Vec<_>>()})
    }

    fn text(answer: &Value) -> Value {
        serde_json::from_str(answer["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn only_a_plain_object_schema_that_requires_what_it_does_not_define_is_left_out() {
        for (schema, undefined) in [
            (
                json!({"type": "object", "properties": {"a": {}}, "required": ["a", "b"]}),
                vec!["b"],
            ),
            (
                json!({"type": "object", "properties": {"a": null}, "required": ["a"]}),
                vec!["a"],
            ),
            (
                json!({"type": "object", "properties": null, "required": ["a"]}),
                vec!["a"],
            ),
            (json!({"type": "object", "required": ["a"]}), vec!["a"]),
            (
                json!({"type": "object", "properties": {"a": {}}, "required": ["a", null]}),
                vec!["null"],
            ),
            (
                json!({"type": "object", "additionalProperties": false, "required": ["a"]}),
                vec!["a"],
            ),
            (
                json!({"type": "object", "properties": {"a": {}}, "required": ["a"]}),
                vec![],
            ),
            (json!({"type": "object", "properties": {"a": {}}}), vec![]),
            (
                json!({"type": "object", "additionalProperties": true, "required": ["a"]}),
                vec![],
            ),
            (
                json!({"type": "object", "$ref": "#/$defs/x", "required": ["a"]}),
                vec![],
            ),
            (
                json!({"type": "object", "allOf": [{}], "required": ["a"]}),
                vec![],
            ),
            (
                json!({"type": "object", "anyOf": [{}], "required": ["a"]}),
                vec![],
            ),
            (
                json!({"type": "object", "oneOf": [{}], "required": ["a"]}),
                vec![],
            ),
            (json!({"required": ["a"]}), vec![]),
            (Value::Null, vec![]),
        ] {
            let good = json!({"name": "good", "inputSchema": {"type": "object"}});
            let tool = json!({"name": "odd", "inputSchema": schema});
            let mut page = json!({"tools": [tool, good], "nextCursor": "n"});
            let before = page.clone();
            let out = quarantine_malformed(&mut page);
            if undefined.is_empty() {
                assert_eq!((out.len(), &page), (0, &before), "{schema}");
            } else {
                assert_eq!(out[0].undefined, undefined, "{schema}");
                assert_eq!(page, json!({"tools": [good], "nextCursor": "n"}));
            }
        }
    }

    #[test]
    fn twelve_tools_stay_and_thirteen_are_shortened() {
        let mut small = list(12);
        assert_eq!(shorten_page(&mut small, true), Shortened::No);
        assert_eq!(small, list(12));

        let mut large = list(13);
        assert_eq!(shorten_page(&mut large, true), Shortened::Yes);
        let tools = large["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 14);
        assert_eq!(tools[13]["name"], DESCRIBE_TOOL);
        assert_eq!(tools[13]["annotations"]["readOnlyHint"], true);
        let first = &tools[0];
        assert_eq!(first["name"], "tool_00");
        assert!(
            first["description"]
                .as_str()
                .unwrap()
                .starts_with("Does thing 0. Long")
        );
        assert!(first["description"].as_str().unwrap().chars().count() <= 160);
        assert_eq!(
            first["inputSchema"],
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "kind": {"type": "string", "enum": ["a", "b"]},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "where": {}
                },
                "required": ["id"]
            })
        );
        for kept in ["title", "annotations", "execution", "_meta"] {
            assert_eq!(first[kept], tool(0)[kept], "{kept}");
        }
        assert!(first.get("outputSchema").is_none());
        assert!(large.to_string().len() * 2 < list(13).to_string().len());
    }

    #[test]
    fn every_required_argument_is_listed_and_many_optional_ones_are_cut() {
        let mut properties = Map::new();
        for n in 0..40 {
            properties.insert(
                format!("p{n:02}"),
                json!({"type": "string", "description": "long text here"}),
            );
        }
        let schema =
            json!({"type": "object", "properties": properties, "required": ["p39", "p38"]});
        let short = short_schema(&schema);
        assert_eq!(short["required"], json!(["p39", "p38"]));
        let listed = short["properties"].as_object().unwrap();
        assert_eq!(listed.len(), 2 + MAX_LISTED_ARGUMENTS);
        assert!(listed.contains_key("p39") && listed.contains_key("p38"));
        assert!(
            short.get("additionalProperties").is_none(),
            "arguments not listed stay allowed"
        );
    }

    #[test]
    fn pages_are_short_and_the_added_tool_is_on_the_first_only() {
        let mut first = list(3);
        first["nextCursor"] = json!("c1");
        assert_eq!(shorten_page(&mut first, true), Shortened::Yes);
        assert_eq!(first["tools"].as_array().unwrap().len(), 4);
        assert_eq!(first["nextCursor"], "c1");
        let mut last = list(3);
        assert_eq!(shorten_page(&mut last, false), Shortened::Yes);
        assert_eq!(last["tools"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_list_that_would_not_shrink_and_a_taken_name_stay() {
        let tiny: Vec<Value> = (0..13)
            .map(|n| json!({"name": format!("t{n}"), "inputSchema": {"type": "object"}}))
            .collect();
        let mut list_of_tiny = json!({"tools": tiny});
        let before = list_of_tiny.clone();
        assert_eq!(shorten_page(&mut list_of_tiny, true), Shortened::No);
        assert_eq!(list_of_tiny, before);

        let mut taken = list(20);
        taken["tools"][4]["name"] = json!(DESCRIBE_TOOL);
        let before = taken.clone();
        assert_eq!(shorten_page(&mut taken, true), Shortened::NameTaken);
        assert_eq!(taken, before);
    }

    #[test]
    fn describe_returns_full_entries_by_name_in_the_order_asked() {
        let message = json!({"method": "tools/call", "params": {"name": DESCRIBE_TOOL, "arguments": {"names": ["tool_07", "tool_02", "nope"]}}});
        let mut call = describe_call(&message).unwrap();
        assert_eq!(call.add_page(&list(20)), None);
        let answer = text(&call.finish());
        assert_eq!(answer["tools"], json!([tool(7), tool(2)]));
        assert_eq!(answer["unknown"], json!(["nope"]));
        assert_eq!(answer["total"], 20);
        assert!(
            describe_call(&json!({"method": "tools/call", "params": {"name": "tool_07"}}))
                .is_none()
        );
        assert!(describe_call(&json!({"method": "tools/list"})).is_none());
    }

    #[test]
    fn describe_searches_all_pages_and_stops_early_for_names() {
        let mut one = list(2);
        one["nextCursor"] = json!("next");
        let two = json!({"tools": [
            {"name": "issue_create", "description": "Create an issue"},
            {"name": "page_create", "description": "Create a page"}
        ]});
        let mut search = DescribeCall::new(Some(&json!({"query": "create ISSUE"})));
        assert_eq!(search.add_page(&one).as_deref(), Some("next"));
        assert_eq!(search.add_page(&two), None);
        let answer = text(&search.finish());
        assert_eq!(answer["tools"][0]["name"], "issue_create");
        assert_eq!(answer["matched"], 2);

        let mut named = DescribeCall::new(Some(&json!({"names": ["tool_01"]})));
        assert_eq!(named.add_page(&one), None, "found on the first page");
        let mut nothing = DescribeCall::new(None);
        nothing.add_page(&two);
        assert_eq!(
            text(&nothing.finish())["names"],
            json!(["issue_create", "page_create"])
        );
    }

    #[test]
    fn describe_reads_a_bounded_number_of_pages() {
        let mut endless = list(1);
        endless["nextCursor"] = json!("again");
        let mut call = DescribeCall::new(Some(&json!({"query": "absent"})));
        let mut pages = 1;
        while call.add_page(&endless).is_some() {
            pages += 1;
        }
        assert_eq!(pages, MAX_DESCRIBE_PAGES);
    }
}
