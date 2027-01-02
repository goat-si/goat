//! Tool call routing and classification.

/// Deepest goat_call nesting a resolver follows; deeper routes have no target (fail closed).
pub const MAX_DISPATCH_DEPTH: usize = 8;

/// Resolve a GOAT dispatcher target without retaining its arguments. Ambiguous or unresolved
/// nested dispatchers return null so screen redaction remains fail-closed.
/// The target spellings follow v1 callArguments.ts; entry aliases must match as written.
pub fn goat_call_target(arguments: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    let mut arguments = arguments;
    let mut depth = 0;
    loop {
        if depth > MAX_DISPATCH_DEPTH {
            return Value::Null;
        }
        let Some(object) = arguments.as_object() else {
            return Value::Null;
        };
        let mut spellings: Vec<&Value> = ["path", "name", "tool"]
            .into_iter()
            .filter_map(|key| object.get(key))
            .collect();
        let joined = match (object.get("resource"), object.get("verb")) {
            (Some(Value::String(resource)), Some(Value::String(verb))) => {
                Some(Value::from(format!("{resource}.{verb}")))
            }
            (None, None) => None,
            _ => return Value::Null,
        };
        spellings.extend(joined.as_ref());
        let args: Vec<&Value> = ["args", "arguments", "input"]
            .into_iter()
            .filter_map(|key| object.get(key))
            .collect();
        let Some(Value::String(path)) = spellings.first().copied() else {
            return Value::Null;
        };
        let agree = spellings.iter().all(|s| s.as_str() == Some(path.as_str()))
            && args.windows(2).all(|pair| pair[0] == pair[1]);
        if !agree || path.chars().count() > 200 || path.contains(['\n', '\r']) {
            return Value::Null;
        }
        if matches!(path.as_str(), "surface.call" | "goat_call") {
            let Some(nested) = args.first() else {
                return Value::Null;
            };
            arguments = nested;
            depth += 1;
        } else {
            return serde_json::json!({ "path": path });
        }
    }
}

/// Strip at most one known Antigravity / MCP display wrapper and optional `default_api:`
/// namespace prefix, returning `None` if empty or containing whitespace (never matches
/// multi-word natural-language sentences).
fn canonical_tool_token(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let inner = if let Some(rest) = trimmed
        .strip_prefix("Running ")
        .or_else(|| trimmed.strip_prefix("Ran "))
    {
        rest.trim()
    } else if let Some(rest) = trimmed
        .strip_prefix("Run ")
        .or_else(|| trimmed.strip_prefix("MCP Tool: "))
        .or_else(|| trimmed.strip_prefix("MCP Tool "))
    {
        let rest = rest.trim();
        rest.strip_suffix('?').unwrap_or(rest)
    } else {
        trimmed
    };
    let inner = inner
        .strip_suffix(" (goat MCP Server)")
        .unwrap_or(inner)
        .trim();
    if inner.is_empty() || inner.chars().any(char::is_whitespace) {
        return None;
    }
    let inner = inner
        .get(..12)
        .filter(|prefix| prefix.eq_ignore_ascii_case("default_api:"))
        .map_or(inner, |_| &inner[12..]);
    // GOAT's MCP server also runs goat_call under its path and goat_<path> names.
    match inner {
        "surface.call" | "goat_surface_call" => Some("goat_call"),
        _ => (!inner.is_empty()).then_some(inner),
    }
}

fn is_prefixed_goat_id(id: &str, suffix: &str) -> bool {
    let tool = suffix.strip_prefix('_').unwrap_or(suffix);
    let (rest, sep_ok): (&str, fn(&str) -> Option<&str>) =
        if let Some(r) = id.strip_prefix("mcp__goat-") {
            (r, |v| v.strip_suffix("__"))
        } else if let Some(r) = id.strip_prefix("mcp_goat-") {
            (r, |v| v.strip_suffix('_'))
        } else if let Some(r) = id.strip_prefix("@goat-") {
            (r, |v| v.strip_suffix('/'))
        } else if let Some(r) = id.strip_prefix("goat-") {
            (r, |v| {
                v.strip_suffix("__")
                    .or_else(|| v.strip_suffix('_'))
                    .or_else(|| v.strip_suffix('.'))
                    .or_else(|| v.strip_suffix('/'))
                    .or_else(|| v.strip_suffix(':'))
            })
        } else {
            return false;
        };
    let Some(before_tool) = rest.strip_suffix(tool) else {
        return false;
    };
    let Some(thread_part) = sep_ok(before_tool) else {
        return false;
    };
    !thread_part.is_empty()
        && thread_part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// True when `input` carries a native shell command payload (`CommandLine` / `command` / `cmd`).
pub fn has_shell_command_input(input: &serde_json::Value) -> bool {
    input.as_object().is_some_and(|object| {
        [
            "CommandLine",
            "command_line",
            "commandLine",
            "command",
            "cmd",
        ]
        .iter()
        .any(|key| object.get(*key).is_some_and(|v| !v.is_null()))
    })
}

/// True when `input` carries an explicit cell-code (`code` / `script`) or MCP routing field
/// (`server` / `ServerName` / `tool` / `ToolName` / `tool_name` / `path` / `args` / `arguments` /
/// `Arguments` / `tool_input`). A decoy shell key alongside any of these fields must never
/// suppress fail-closed screen identity checks or redaction.
pub fn has_cell_or_mcp_routing_input(input: &serde_json::Value) -> bool {
    input.as_object().is_some_and(|object| {
        [
            "code",
            "script",
            "server",
            "ServerName",
            "tool",
            "ToolName",
            "tool_name",
            "path",
            "args",
            "arguments",
            "Arguments",
            "tool_input",
        ]
        .iter()
        .any(|key| object.get(*key).is_some_and(|v| !v.is_null()))
    })
}

/// True when `input` looks like a pure native shell command payload (`CommandLine` / `command` /
/// `cmd`) with no cell-code or MCP routing fields.
pub fn is_pure_shell_command_input(input: &serde_json::Value) -> bool {
    has_shell_command_input(input) && !has_cell_or_mcp_routing_input(input)
}

/// True when `raw` is a single canonical direct GOAT screen tool token (with optional single
/// Antigravity/MCP display wrapper), never a multi-word natural-language sentence.
pub fn is_direct_screen_tool_name(raw: &str) -> bool {
    canonical_tool_token(raw).is_some_and(|id| {
        matches!(
            id,
            "goat_screen_run"
                | "goat_goat_screen_run"
                | "goat__goat_screen_run"
                | "mcp__goat__goat_screen_run"
                | "mcp_goat_goat_screen_run"
                | "goat/goat_screen_run"
                | "goat.goat_screen_run"
                | "goat:goat_screen_run"
                | "@goat/goat_screen_run"
        ) || is_prefixed_goat_id(id, "_goat_screen_run")
            || id.eq_ignore_ascii_case("screen.run")
            || id.eq_ignore_ascii_case("mcp__goat__screen.run")
            || id.eq_ignore_ascii_case("mcp_goat_screen.run")
            || id.eq_ignore_ascii_case("goat__screen.run")
            || id.eq_ignore_ascii_case("goat/screen.run")
            || id.eq_ignore_ascii_case("goat.screen.run")
    })
}

/// Classify before provider payloads are bounded: truncation can discard the nested path.
/// Unambiguous Universal Code Mode (`goat_run` / `code.run`) calls return `false` here; use
/// [is_code_run_tool_call] or [is_cell_tool_call] when matching Code Mode calls.
///
/// Strict canonical tool identity matching only: never matches arbitrary words inside
/// natural-language titles, while decoy shell keys never bypass direct or MCP proxy identity.
///
/// A GOAT dispatcher (`goat_call`) whose target does not resolve (no path, conflicting spellings,
/// missing or disagreeing wrapper arguments, conflicting nested routing) still answers `true`
/// here (fail closed); [is_unresolved_goat_call] tells it apart so it is named honestly.
pub fn is_screen_tool_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    screen_class(name, input) != ScreenClass::No
}

/// True when a tool call is GOAT's dispatcher (`goat_call`, directly or through an MCP proxy such
/// as Antigravity's `call_mcp_tool`) whose target GOAT cannot resolve: no `path`, conflicting
/// spellings or routing, or missing / disagreeing / unparseable wrapper arguments. Such a call is
/// still treated as a screen call for redaction and approvals (fail closed), but it is not GOAT's
/// screen tool and is labelled [UNRESOLVED_GOAT_CALL_TITLE].
pub fn is_unresolved_goat_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    screen_class(name, input) == ScreenClass::Unresolved
}

/// The title a redacted unresolved goat_call shows (see [is_unresolved_goat_call]).
pub const UNRESOLVED_GOAT_CALL_TITLE: &str = "goat_call (unresolved target)";

/// Longest JSON-string proxy `Arguments` that routing parses; a longer one does not resolve.
pub const MAX_STRING_ARGUMENTS_BYTES: usize = 256 * 1024;

/// A proxy's `Arguments` sent as a JSON string (Antigravity's `call_mcp_tool` types it as raw
/// JSON): the object it encodes, or None. Strict, so a string never resolves where the object would
/// not: the size is checked before parsing, the text must be one JSON object, and a key repeated in
/// any object (which parsers resolve differently) rejects it.
pub fn parse_string_arguments(text: &str) -> Option<serde_json::Value> {
    use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
    use serde_json::{Map, Number, Value};

    struct Strict;
    impl<'de> DeserializeSeed<'de> for Strict {
        type Value = Value;
        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
            deserializer.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Strict {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("JSON without repeated keys")
        }
        fn visit_bool<E: Error>(self, v: bool) -> Result<Value, E> {
            Ok(Value::Bool(v))
        }
        fn visit_i64<E: Error>(self, v: i64) -> Result<Value, E> {
            Ok(Value::from(v))
        }
        fn visit_u64<E: Error>(self, v: u64) -> Result<Value, E> {
            Ok(Value::from(v))
        }
        fn visit_f64<E: Error>(self, v: f64) -> Result<Value, E> {
            Number::from_f64(v)
                .map(Value::Number)
                .ok_or_else(|| E::custom("not a JSON number"))
        }
        fn visit_str<E: Error>(self, v: &str) -> Result<Value, E> {
            Ok(Value::String(v.to_owned()))
        }
        fn visit_unit<E: Error>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut out = Vec::new();
            while let Some(value) = seq.next_element_seed(Strict)? {
                out.push(value);
            }
            Ok(Value::Array(out))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut out = Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if out.contains_key(&key) {
                    return Err(A::Error::custom("repeated key"));
                }
                let value = map.next_value_seed(Strict)?;
                out.insert(key, value);
            }
            Ok(Value::Object(out))
        }
    }

    if text.len() > MAX_STRING_ARGUMENTS_BYTES {
        return None;
    }
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = Strict.deserialize(&mut deserializer).ok()?;
    deserializer.end().ok()?;
    value.is_object().then_some(value)
}

/// A wrapper's arguments value as routing reads it: a JSON-string object decoded by
/// [parse_string_arguments], anything else as it is (a non-object never resolves).
fn proxy_arguments(value: &serde_json::Value) -> std::borrow::Cow<'_, serde_json::Value> {
    match value.as_str().and_then(parse_string_arguments) {
        Some(parsed) => std::borrow::Cow::Owned(parsed),
        None => std::borrow::Cow::Borrowed(value),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenClass {
    No,
    Screen,
    /// A GOAT dispatcher whose target does not resolve.
    Unresolved,
}

/// GOAT's dispatcher named as an MCP tool identity (`tool_name` / `ToolName`).
fn is_dispatcher_identity(name: &str) -> bool {
    matches!(
        name,
        "goat_call"
            | "goat_goat_call"
            | "goat__goat_call"
            | "mcp__goat__goat_call"
            | "mcp_goat_goat_call"
    ) || is_prefixed_goat_id(name, "_goat_call")
        || matches!(name, "surface.call" | "goat_surface_call")
}

/// True when any level of a (possibly nested) goat_call route names another tool or server: such a
/// route is never trusted to reach the target its `path` spells.
fn nested_routing_conflict(args: &serde_json::Value) -> bool {
    use serde_json::Value;
    let mut level = args;
    for _ in 0..=MAX_DISPATCH_DEPTH {
        for key in ["tool_name", "ToolName"] {
            if level
                .get(key)
                .is_some_and(|v| !v.as_str().is_some_and(is_dispatcher_identity))
            {
                return true;
            }
        }
        for key in ["server", "ServerName"] {
            if level.get(key).is_some_and(|v| v.as_str() != Some("goat")) {
                return true;
            }
        }
        let path = ["path", "name", "tool"]
            .iter()
            .find_map(|key| level.get(key).and_then(Value::as_str));
        let joined = level
            .get("resource")
            .and_then(Value::as_str)
            .zip(level.get("verb").and_then(Value::as_str))
            .map(|(r, v)| format!("{r}.{v}"));
        if !matches!(
            path.or(joined.as_deref()),
            Some("surface.call" | "goat_call")
        ) {
            return false;
        }
        let Some(next) = ["args", "arguments", "input"]
            .iter()
            .find_map(|key| level.get(key))
        else {
            return false;
        };
        level = next;
    }
    false
}

fn screen_class(name: Option<&str>, input: &serde_json::Value) -> ScreenClass {
    use serde_json::Value;
    if is_code_run_tool_call(name, input) {
        return ScreenClass::No;
    }
    fn direct(raw: &str) -> bool {
        is_direct_screen_tool_name(raw)
    }
    fn dispatcher(raw: &str) -> bool {
        canonical_tool_token(raw).is_some_and(|id| {
            matches!(
                id,
                "goat_call"
                    | "goat_goat_call"
                    | "goat__goat_call"
                    | "mcp__goat__goat_call"
                    | "mcp_goat_goat_call"
                    | "goat/goat_call"
                    | "goat.goat_call"
                    | "goat:goat_call"
                    | "@goat/goat_call"
            ) || is_prefixed_goat_id(id, "_goat_call")
        })
    }
    let own = name.unwrap_or_default().trim();
    if direct(own) {
        return ScreenClass::Screen;
    }
    let proxy = own.is_empty()
        || own == "MCP Tool"
        || own.starts_with("MCP Tool ")
        || own.starts_with("MCP Tool:")
        || canonical_tool_token(own).is_some_and(|tok| matches!(tok, "use_tool" | "call_mcp_tool"));
    let object = input.as_object();
    let get = |key: &str| object.and_then(|o| o.get(key));
    // `tool` is also a route spelling, unless a server identifies it as an MCP tool.
    let has_server = get("server").is_some() || get("ServerName").is_some();
    let identities = [
        get("tool_name"),
        get("ToolName"),
        if has_server { get("tool") } else { None },
    ];
    // Identity aliases that name different tools, one of them GOAT's dispatcher: which tool runs
    // is unknown, so it is an unresolved goat_call even if another alias names the screen tool.
    {
        let named: Vec<&Value> = identities.iter().flatten().copied().collect();
        if named.windows(2).any(|pair| pair[0] != pair[1])
            && named
                .iter()
                .any(|v| v.as_str().is_some_and(|s| is_dispatcher_identity(s.trim())))
        {
            return ScreenClass::Unresolved;
        }
    }
    if ["tool", "name"]
        .iter()
        .any(|key| get(key).and_then(Value::as_str).is_some_and(direct))
        || identities
            .iter()
            .flatten()
            .any(|v| v.as_str().is_some_and(direct))
    {
        return ScreenClass::Screen;
    }
    let embedded_dispatcher = identities
        .iter()
        .flatten()
        .any(|v| v.as_str().is_some_and(dispatcher));
    let is_dispatcher = dispatcher(own) || (proxy && embedded_dispatcher);
    if !is_dispatcher {
        if get("tool_name").is_some()
            && ["path", "name", "resource", "verb"]
                .iter()
                .any(|key| get(key).is_some())
            && goat_call_target(input)
                .get("path")
                .and_then(Value::as_str)
                .is_none_or(|path| matches!(path, "screen.run" | "goat_screen_run"))
        {
            return ScreenClass::Screen;
        }
        let proxy_to_goat = !own.is_empty()
            && proxy
            && identities.iter().all(|v| v.is_none())
            && [get("server"), get("ServerName")]
                .iter()
                .flatten()
                .all(|v| v.as_str() == Some("goat"));
        return if proxy_to_goat {
            ScreenClass::Screen
        } else {
            ScreenClass::No
        };
    }
    if [get("server"), get("ServerName")]
        .iter()
        .flatten()
        .any(|v| v.as_str() != Some("goat"))
    {
        // Names another server: not known to be GOAT's dispatcher, so it keeps the generic
        // fail-closed screen class.
        return ScreenClass::Screen;
    }
    if identities
        .iter()
        .flatten()
        .any(|v| !v.as_str().is_some_and(is_dispatcher_identity))
    {
        // GOAT's dispatcher with an alias naming another tool: which one runs is unknown.
        return ScreenClass::Unresolved;
    }
    // From here on the call is GOAT's dispatcher: anything that keeps its target from resolving is
    // an unresolved goat_call (still fail closed), never GOAT's screen tool.
    let route_fields = ["path", "name", "resource", "verb"];
    let is_wrapper = has_server
        || get("ToolName").is_some()
        || (get("tool_name").is_some() && !route_fields.iter().any(|k| get(k).is_some()));
    let args = if is_wrapper {
        let values: Vec<_> = ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .filter_map(|key| get(key))
            .map(proxy_arguments)
            .collect();
        if values.is_empty() || !values.windows(2).all(|p| p[0] == p[1]) {
            return ScreenClass::Unresolved;
        }
        let Some(first) = values.into_iter().next() else {
            return ScreenClass::Unresolved;
        };
        first
    } else {
        std::borrow::Cow::Borrowed(input)
    };
    if nested_routing_conflict(&args) {
        return ScreenClass::Unresolved;
    }
    match goat_call_target(&args).get("path").and_then(Value::as_str) {
        Some("screen.run" | "goat_screen_run") => ScreenClass::Screen,
        Some(_) => ScreenClass::No,
        None => ScreenClass::Unresolved,
    }
}

/// True when a tool call is GOAT's own Universal Code Mode runner (`goat_run` / `goat_code_run` /
/// `goat_call` targeting `code.run`). Unlike [is_screen_tool_call] (which covers both screen and
/// code cells for log redaction), this distinguishes Code Mode calls from `goat_screen_run` so
/// ACP normalization preserves `goat_run` identity instead of relabelling it as `goat_screen_run`.
///
/// Strict identity matching only: never matches arbitrary tokens inside free-text titles or shell
/// command payloads (e.g. `"Run echo goat_run && rm -rf /"` or `"Bash: goat_run"`).
pub fn is_code_run_tool_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    use serde_json::Value;

    fn is_direct_code_run_id(id: &str) -> bool {
        matches!(
            id,
            "goat_run"
                | "goat_goat_run"
                | "goat__goat_run"
                | "mcp__goat__goat_run"
                | "mcp_goat_goat_run"
                | "goat/goat_run"
                | "goat.goat_run"
                | "goat:goat_run"
                | "@goat/goat_run"
                | "goat_code_run"
                | "goat_goat_code_run"
                | "goat__goat_code_run"
                | "mcp__goat__goat_code_run"
                | "mcp_goat_goat_code_run"
                | "goat/goat_code_run"
                | "goat.goat_code_run"
                | "goat:goat_code_run"
                | "@goat/goat_code_run"
        ) || is_prefixed_goat_id(id, "_goat_run")
            || is_prefixed_goat_id(id, "_goat_code_run")
            || id.eq_ignore_ascii_case("code.run")
            || id.eq_ignore_ascii_case("mcp__goat__code.run")
            || id.eq_ignore_ascii_case("mcp_goat_code.run")
            || id.eq_ignore_ascii_case("goat__code.run")
            || id.eq_ignore_ascii_case("goat/code.run")
            || id.eq_ignore_ascii_case("goat.code.run")
    }

    fn is_qualified_code_run_id(id: &str) -> bool {
        matches!(
            id,
            "goat_goat_run"
                | "goat__goat_run"
                | "mcp__goat__goat_run"
                | "mcp_goat_goat_run"
                | "goat/goat_run"
                | "goat.goat_run"
                | "goat:goat_run"
                | "@goat/goat_run"
                | "goat_goat_code_run"
                | "goat__goat_code_run"
                | "mcp__goat__goat_code_run"
                | "mcp_goat_goat_code_run"
                | "goat/goat_code_run"
                | "goat.goat_code_run"
                | "goat:goat_code_run"
                | "@goat/goat_code_run"
        ) || is_prefixed_goat_id(id, "_goat_run")
            || is_prefixed_goat_id(id, "_goat_code_run")
            || id.eq_ignore_ascii_case("mcp__goat__code.run")
            || id.eq_ignore_ascii_case("mcp_goat_code.run")
            || id.eq_ignore_ascii_case("goat__code.run")
            || id.eq_ignore_ascii_case("goat/code.run")
            || id.eq_ignore_ascii_case("goat.code.run")
    }

    fn is_dispatcher_id(id: &str) -> bool {
        matches!(
            id,
            "goat_call"
                | "goat_goat_call"
                | "goat__goat_call"
                | "mcp__goat__goat_call"
                | "mcp_goat_goat_call"
                | "goat/goat_call"
                | "goat.goat_call"
                | "goat:goat_call"
                | "@goat/goat_call"
                | "surface.call"
                | "goat_surface_call"
        ) || is_prefixed_goat_id(id, "_goat_call")
    }

    fn is_qualified_dispatcher_id(id: &str) -> bool {
        matches!(
            id,
            "goat_goat_call"
                | "goat__goat_call"
                | "mcp__goat__goat_call"
                | "mcp_goat_goat_call"
                | "goat/goat_call"
                | "goat.goat_call"
                | "goat:goat_call"
                | "@goat/goat_call"
        ) || is_prefixed_goat_id(id, "_goat_call")
    }

    fn direct_code_run(raw: &str) -> bool {
        canonical_tool_token(raw).is_some_and(is_direct_code_run_id)
    }

    fn dispatcher(raw: &str) -> bool {
        canonical_tool_token(raw).is_some_and(is_dispatcher_id)
    }

    fn is_proxy_name(raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed == "MCP Tool"
            || trimmed.starts_with("MCP Tool ")
            || trimmed.starts_with("MCP Tool:")
        {
            return true;
        }
        canonical_tool_token(trimmed).is_some_and(|tok| matches!(tok, "use_tool" | "call_mcp_tool"))
    }

    let object = input.as_object();
    let get = |key: &str| object.and_then(|o| o.get(key));
    if has_shell_command_input(input) {
        return false;
    }
    if [get("server"), get("ServerName")]
        .iter()
        .flatten()
        .any(|v| v.as_str() != Some("goat"))
    {
        return false;
    }
    let has_server = get("server").is_some() || get("ServerName").is_some();
    let identities = [
        get("tool_name"),
        get("ToolName"),
        if has_server { get("tool") } else { None },
    ];
    let own = name.unwrap_or_default().trim();
    if direct_code_run(own) {
        if identities
            .iter()
            .flatten()
            .any(|v| !v.as_str().map(str::trim).is_some_and(is_direct_code_run_id))
        {
            return false;
        }
        return true;
    }
    let proxy = is_proxy_name(own);
    let embedded_direct = identities.iter().flatten().any(|v| {
        v.as_str().map(str::trim).is_some_and(|id| {
            if has_server {
                is_direct_code_run_id(id)
            } else {
                is_qualified_code_run_id(id)
            }
        })
    }) && identities.iter().flatten().all(|v| {
        v.as_str().map(str::trim).is_some_and(|id| {
            if has_server {
                is_direct_code_run_id(id)
            } else {
                is_qualified_code_run_id(id)
            }
        })
    });
    if proxy && embedded_direct {
        return true;
    }
    let embedded_id = |v: &&Value| {
        v.as_str().map(str::trim).is_some_and(|id| {
            if has_server {
                is_dispatcher_id(id)
            } else {
                is_qualified_dispatcher_id(id)
            }
        })
    };
    // Every identity alias must name the dispatcher: one foreign alias makes the route unresolved
    // (C-gate review), never Code Mode.
    let embedded_dispatcher = identities.iter().flatten().any(embedded_id)
        && identities.iter().flatten().all(embedded_id);
    let own_dispatcher = dispatcher(own)
        && !identities
            .iter()
            .flatten()
            .any(|v| !v.as_str().map(str::trim).is_some_and(is_dispatcher_id));
    if !(own_dispatcher || (proxy && embedded_dispatcher)) {
        return false;
    }
    let route_fields = ["path", "name", "resource", "verb"];
    let is_wrapper = has_server
        || get("ToolName").is_some()
        || (get("tool_name").is_some() && !route_fields.iter().any(|k| get(k).is_some()));
    let args = if is_wrapper {
        let values: Vec<_> = ["tool_input", "Arguments", "arguments", "args", "input"]
            .iter()
            .filter_map(|key| get(key))
            .map(proxy_arguments)
            .collect();
        if values.is_empty() || !values.windows(2).all(|p| p[0] == p[1]) {
            return false;
        }
        let Some(first) = values.into_iter().next() else {
            return false;
        };
        first
    } else {
        std::borrow::Cow::Borrowed(input)
    };
    // A nested route naming another tool or server is unresolved, never Code Mode.
    if nested_routing_conflict(&args) {
        return false;
    }
    matches!(
        goat_call_target(&args).get("path").and_then(Value::as_str),
        Some("code.run" | "goat_run" | "goat_code_run")
    )
}

static VAULT_TOOL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"(?i)^(?:(?:mcp__?|@)?goat(?:-[a-z0-9_-]+|_direct)?(?:__|[./:_]))?(?:goat_)?",
        r"(?:vault[._][a-z0-9_.-]+|secret[._](?:set|save|create|rotate|update|delete|revoke))$"
    ))
    .unwrap()
});

fn sensitive_action(text: &str) -> bool {
    text.contains("create_secret")
        || text.contains("rotate_secret")
        || text.contains("mcpServers")
        || text.contains("cliProxyEndpoint")
}

pub(super) fn vault_text(text: &str) -> bool {
    // A bare dotted name can also be a file argument. Only a tool position
    // identifies it in free text. Structured calls always use is_vault_call.
    let mut tool = true;
    let tokens =
        text.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.' | '-' | '/'));
    for token in tokens.filter(|s| !s.is_empty()) {
        if (tool || !token.starts_with("vault.") || token == "vault.store")
            && VAULT_TOOL.is_match(token)
        {
            return true;
        }
        tool = matches!(
            token,
            "acp-mcp-call" | "goat_call" | "goat.call" | "surface.call"
        ) || matches!(token, "path" | "name" | "tool" | "tool_name" | "ToolName")
            || matches!(token, "Allow" | "Run" | "Running" | "Tool");
    }
    sensitive_action(text)
        || (text.contains("resource")
            && text.contains("verb")
            && (text.contains("vault") || text.contains("secret")))
}

/// Classify before reducing a provider's arguments to a dispatch target. Below a
/// concrete target a path or name is data, such as a file called vault.rs.
pub fn is_vault_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    use serde_json::Value;
    fn sensitive(value: &Value, depth: usize) -> bool {
        if depth > 32 {
            return true;
        }
        match value {
            Value::Object(map) => map
                .iter()
                .any(|(k, v)| sensitive_action(k) || sensitive(v, depth + 1)),
            Value::Array(list) => list.iter().any(|v| sensitive(v, depth + 1)),
            Value::String(s) => {
                sensitive_action(s)
                    || (s.trim_start().starts_with('{')
                        && s.contains(r"\u")
                        && parse_string_arguments(s).is_none_or(|mut args| {
                            let hit = sensitive(&args, depth + 1);
                            super::sanitize::wipe(&mut args);
                            hit
                        }))
            }
            _ => false,
        }
    }

    fn named(id: &str, input: &Value) -> bool {
        let control = [
            "control.plan",
            "control_plan",
            "control.run",
            "control_run",
            "environment.settings_update",
            "environment_settings_update",
        ];
        VAULT_TOOL.is_match(id) || control.iter().any(|n| id.ends_with(n)) && sensitive(input, 0)
    }

    fn check(name: Option<&str>, input: &Value, depth: usize) -> bool {
        if depth > MAX_DISPATCH_DEPTH + 2 {
            return true;
        }
        let wrappers = [
            "goat_call",
            "surface.call",
            "goat_surface_call",
            "use_tool",
            "call_mcp_tool",
        ];
        let wrapper = |id: &str| wrappers.iter().any(|n| id.ends_with(n));
        let proxy_names = ["tool_name", "toolName", "ToolName"];
        let proxy = proxy_names.iter().any(|k| input.get(k).is_some())
            || input.get("ServerName").is_some()
            || input.get("server").is_some();
        if let Some(id) = name.and_then(canonical_tool_token) {
            if named(id, input) {
                return true;
            }
            if !proxy && !wrapper(id) {
                return false;
            }
        }
        if let Some(text) = input.as_str() {
            let Some(mut parsed) = parse_string_arguments(text) else {
                return vault_text(text);
            };
            let matched = check(None, &parsed, depth + 1);
            super::sanitize::wipe(&mut parsed);
            return matched;
        }
        if !input.is_object() {
            return false;
        }
        let target = goat_call_target(input);
        let path = target
            .get("path")
            .and_then(Value::as_str)
            .and_then(canonical_tool_token);
        if !proxy
            && let Some(id) = path
            && !wrapper(id)
        {
            return named(id, input);
        }
        let ids = |k| {
            input
                .get(k)
                .and_then(Value::as_str)
                .and_then(canonical_tool_token)
        };
        let mut tools = proxy_names.into_iter().chain(["tool"]).filter_map(ids);
        if tools
            .clone()
            .chain(["path", "name"].into_iter().filter_map(ids))
            .chain(path)
            .any(|id| named(id, input))
        {
            return true;
        }
        if proxy && tools.clone().next().is_some() && !tools.any(wrapper) {
            return false;
        }
        ["tool_input", "Arguments", "arguments", "args", "input"]
            .into_iter()
            .filter_map(|k| input.get(k))
            .any(|args| check(None, args, depth + 1))
    }
    check(name, input, 0)
}

/// True when a tool call is GOAT's own `thread.send`: called by name on GOAT's MCP server (`goat`,
/// its `goat-direct` twin or a per-thread `goat-<thread>` name), or through `goat_call` with that path.
/// A name another server qualifies does not match, and neither does a call that does not resolve.
/// Names are all it has: a bare `thread_send` or a server someone called `goat-x` reads as GOAT's own,
/// so what is kept of the result is redacted and bounded whoever wrote it.
pub fn is_thread_send_tool_call(name: Option<&str>, input: &serde_json::Value) -> bool {
    const SEND: [&str; 5] = [
        "goat_thread_send",
        "goat_thread_send_attachments",
        "thread_send",
        "thread.send",
        "thread.send_attachments",
    ];
    /// The tool part of a name GOAT's server qualifies, or the name itself when it is bare.
    fn own_tool(token: &str) -> &str {
        for server in ["goat-direct", "goat_direct", "goat"] {
            for (open, close) in [
                ("mcp__", "__"),
                ("mcp_", "_"),
                ("@", "/"),
                ("", "__"),
                ("", "/"),
                ("", "."),
                ("", ":"),
                ("", "_"),
            ] {
                if let Some(tool) = token
                    .strip_prefix(open)
                    .and_then(|rest| rest.strip_prefix(server))
                    .and_then(|rest| rest.strip_prefix(close))
                {
                    return tool;
                }
            }
        }
        token
    }
    let foreign_server = ["server", "ServerName"]
        .into_iter()
        .filter_map(|key| input.get(key))
        .any(|v| !matches!(v.as_str(), Some("goat" | "goat-direct" | "goat_direct")));
    if foreign_server || has_shell_command_input(input) {
        return false;
    }
    let Some(token) = name.and_then(canonical_tool_token) else {
        return false;
    };
    let names = [token, own_tool(token)];
    if names.iter().any(|n| SEND.contains(n)) || SEND.iter().any(|n| is_prefixed_goat_id(token, n))
    {
        return true;
    }
    let dispatcher = names
        .iter()
        .any(|n| matches!(*n, "goat_call" | "surface.call" | "goat_surface_call"))
        || is_prefixed_goat_id(token, "_goat_call");
    dispatcher
        && goat_call_target(input)
            .get("path")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| SEND.contains(&path))
}

#[cfg(test)]
mod thread_send_identity_tests {
    use super::is_thread_send_tool_call;
    use serde_json::{Value, json};

    #[test]
    fn only_goats_own_thread_send_matches() {
        let path = json!({ "path": "thread.send" });
        for (name, input) in [
            ("mcp__goat__goat_call", &path),
            ("goat.goat_call", &path),
            ("goat-direct.goat_call", &path),
            ("mcp__goat-thr_1__goat_call", &path),
            ("goat_call", &path),
            ("goat_goat_call", &path),
            ("mcp__goat__goat_thread_send", &Value::Null),
            ("goat-direct.goat_thread_send", &Value::Null),
            ("goat_thread_send", &Value::Null),
            ("goat-thr_1_goat_thread_send", &Value::Null),
            ("goat-thr_1_thread_send", &Value::Null),
            ("goat_call", &json!({ "tool": "goat_thread_send" })),
        ] {
            assert!(is_thread_send_tool_call(Some(name), input), "{name}");
        }
        for (name, input) in [
            ("mcp__other__goat_thread_send", Value::Null),
            ("other.thread.send", Value::Null),
            ("mcp__goat__goat_call", json!({ "path": "thread.read" })),
            ("mcp__goat__goat_call", Value::Null),
            (
                "mcp__goat__goat_call",
                json!({ "path": "thread.send", "name": "thread.read" }),
            ),
            (
                "goat_call",
                json!({ "path": "thread.send", "server": "other" }),
            ),
            ("goat_thread_send", json!({ "command": "echo" })),
            ("send a message", Value::Null),
        ] {
            assert!(
                !is_thread_send_tool_call(Some(name), &input),
                "{name} {input}"
            );
        }
        assert!(!is_thread_send_tool_call(None, &path));
    }
}
