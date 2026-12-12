//! Every production axum GET route of the host is classified for the wire (P14-1).
//!
//! Axum cannot list its routes at run time, so this test reads the router sources of every
//! `crates/goat2-host*` crate: each `.route(<path>, <method router>)` and `.route_service(..)` whose
//! method router can answer GET (a `get`, `any`, `head` or `on` call, or a router built elsewhere,
//! which counts as GET), and each `.nest*` / `.fallback*`, outside test files, `#[cfg(test)]` items,
//! comments and strings. Each must have exactly one class in [ROUTES]; a class whose route is gone
//! fails too, so the table never goes stale. A new GET route therefore says how it travels:
//!
//! - [Wire::Snapshot]: behind `goat2_host_ws::http_wire::snapshot` (zstd + weak `ETag` / `304`);
//!   checked against the router source (the layer on the route, or the router's merge in
//!   `crates/goat2-host/src/server.rs` with `.layer(wire())`).
//! - [Wire::NoStore]: answers `Cache-Control: no-store` (secrets, one-shot and per-request reads),
//!   which the snapshot middleware passes through untouched; the defining file must say `no-store`.
//! - [Wire::Stream]: a WebSocket upgrade or a long-lived stream; its frames are budgeted by
//!   `tests/wire_budget.rs`.
//! - [Wire::Media]: binary media with its own validators (`ETag` / `304`, `Range`).
//! - [Wire::Exempt]: left as it is on purpose, with the reason.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wire {
    Snapshot,
    NoStore,
    Stream,
    Media,
    Exempt(&'static str),
}

/// The class of every GET route, keyed by its path: a string literal, a `&str` constant or a
/// `format!` of constants resolved to the path string (otherwise the expression as written,
/// whitespace removed, after `expr:`). The same path in two routers (a UI and a phone or peer
/// router) shares one class.
const ROUTES: &[(&str, Wire)] = &[
    // UI, phone and peer WebSockets: frames are budgeted by tests/wire_budget.rs.
    ("/ws", Wire::Stream),
    ("/ws/speech/{session_id}", Wire::Stream),
    ("/mesh/cards", Wire::Stream),
    ("/mesh/thread", Wire::Stream),
    ("/mesh/panel_stream", Wire::Stream),
    ("/mesh/host_status", Wire::Stream),
    ("/mesh/live_heads", Wire::Stream),
    ("/mesh/usage", Wire::Stream),
    ("/mesh/mux", Wire::Stream),
    ("/mesh/rpc", Wire::Stream),
    ("/mesh/memory", Wire::Stream),
    ("/mesh/search", Wire::Stream),
    // Server-sent events and NDJSON streams.
    ("/api/device/events", Wire::Stream),
    ("/lifecycle/cua/events", Wire::Stream),
    // MCP streamable HTTP for engines on loopback: GET is the event stream.
    ("/mcp", Wire::Stream),
    // Physical iOS video and input sockets (the proxy answers no-store on every response).
    ("/api/device/physical-ios/{udid}/{action}", Wire::Stream),
    // Read-heavy JSON behind http_wire::snapshot.
    ("/diagnostics", Wire::Snapshot),
    ("/help/docs", Wire::Snapshot),
    ("/api/fleet/decommissions", Wire::Snapshot),
    ("/api/fleet/drain-state", Wire::Snapshot),
    ("/debug/mesh", Wire::Snapshot),
    // Asset files: strong ETag, 304 and Range (wire_budget media rows).
    ("/api/assets/{token}/{name}", Wire::Media),
    // no-store: secrets, tokens, per-request state, one-shot reads (snapshot passes them through).
    ("/api/artifacts/render/{token}/{slug}", Wire::NoStore),
    (
        "/api/threads/{thread_id}/code-cell-scripts/{blob_id}",
        Wire::NoStore,
    ),
    ("/s/{token}", Wire::NoStore),
    ("/api/device/state", Wire::NoStore),
    ("/api/device/physical-ios/devices", Wire::NoStore),
    ("/api/device/physical-ios/agent-token", Wire::NoStore),
    ("/api/device/physical-ios/input-ticket", Wire::NoStore),
    ("/api/account/status", Wire::NoStore),
    ("/api/account/pending", Wire::NoStore),
    ("/api/account/web-sessions", Wire::NoStore),
    ("/api/account/phone/bind-sign-key/pending", Wire::NoStore),
    ("/api/account/phone-admits", Wire::NoStore),
    ("/api/account/room-key", Wire::NoStore),
    ("/api/bots/avatars/{filename}", Wire::NoStore),
    ("/api/channels/oauth/callback", Wire::NoStore),
    ("/api/fleet/runtime-status", Wire::NoStore),
    ("/api/fleet/remote-mcp/status", Wire::NoStore),
    ("/api/mcp/oauth/status", Wire::NoStore),
    ("/api/mcp/oauth/callback", Wire::NoStore),
    ("/api/mcp/oauth/remote/status", Wire::NoStore),
    ("/peer/mcp/oauth/status", Wire::NoStore),
    ("/api/media-gen/capabilities", Wire::NoStore),
    ("/api/media-gen/library", Wire::NoStore),
    ("/api/media-gen/file/{token}", Wire::NoStore),
    ("/api/pen/pair/result", Wire::NoStore),
    // Left as they are, with the reason.
    (
        "/health",
        Wire::Exempt(
            "liveness probe with process identity, read per check by the app and service manager",
        ),
    ),
    (
        "/lifecycle",
        Wire::Exempt(
            "app supervisor status on loopback, a few hundred bytes read per supervision step",
        ),
    ),
    (
        "/lifecycle/cua/status",
        Wire::Exempt("computer-use helper status on loopback, small JSON read per check"),
    ),
    (
        "/lifecycle/cua/permissions",
        Wire::Exempt("computer-use permission state on loopback, small JSON read per check"),
    ),
    (
        "/api/account/oauth/callback",
        Wire::Exempt("one-shot OAuth browser callback page (HTML with a per-login nonce)"),
    ),
    (
        "/api/device-hub/{*path}",
        Wire::Exempt(
            "reverse proxy to the local device hub: bodies and streams pass as the hub sends them",
        ),
    ),
    (
        "/mcp/gateway/{server}",
        Wire::Exempt(
            "OAuth MCP gateway: forwards the upstream MCP server's JSON-RPC and event stream unchanged",
        ),
    ),
    (
        "/api/speech/status",
        Wire::Exempt(
            "speech capability status for the voice UI, small JSON; not behind http_wire yet",
        ),
    ),
    (
        "/api/speech/models",
        Wire::Exempt(
            "speech model install state for the voice UI; not behind http_wire yet (Snapshot candidate)",
        ),
    ),
    (
        "/api/speech/catalog",
        Wire::Exempt(
            "speech model catalog for the voice settings page; not behind http_wire yet (Snapshot candidate)",
        ),
    ),
];

/// Routers `crates/goat2-host/src/server.rs` merges with `.layer(wire())` and that hold Snapshot
/// routes: the head of the merged expression in server.rs, and the file that defines it.
const WIRE_LAYERED: &[(&str, &str)] = &[
    (
        "fleet_control_router(",
        "crates/goat2-host-core/src/control/fleet_http.rs",
    ),
    (
        "crate::remote_links::debug_router(",
        "crates/goat2-host-mesh/src/remote_links.rs",
    ),
];

/// One route registration found in the sources.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    /// `route`, `route_service`, `nest`, `nest_service`, `fallback` or `fallback_service`.
    call: &'static str,
    key: String,
    /// The method router as written (whitespace collapsed).
    methods: String,
    file: String,
    line: usize,
}

const CALLS: [&str; 6] = [
    "route_service",
    "route",
    "nest_service",
    "nest",
    "fallback_service",
    "fallback",
];
/// Method router calls that answer GET (axum's `get` also answers HEAD).
const GET_METHODS: [&str; 7] = [
    "get",
    "get_service",
    "any",
    "any_service",
    "head",
    "on",
    "on_service",
];
/// Method router calls that answer other methods only.
const OTHER_METHODS: [&str; 12] = [
    "post",
    "put",
    "delete",
    "patch",
    "options",
    "trace",
    "connect",
    "post_service",
    "put_service",
    "delete_service",
    "patch_service",
    "options_service",
];

/// `src` with comments and the contents of string and char literals replaced by spaces, byte for
/// byte, so structure can be read from the result and text cut from `src` at the same offsets.
fn mask(src: &str) -> Vec<u8> {
    mask_with(src, true)
}

/// [mask], blanking string and char literal contents only when `strings` is set.
fn mask_with(src: &str, strings: bool) -> Vec<u8> {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for byte in &mut out[from..to] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = b[i..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(b.len(), |p| i + p);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let (mut depth, mut j) = (1, i + 2);
                while j < b.len() && depth > 0 {
                    if b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
                        depth += 1;
                        j += 2;
                    } else if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
                        depth -= 1;
                        j += 2;
                    } else {
                        j += 1;
                    }
                }
                blank(&mut out, i, j);
                i = j;
            }
            b'r' | b'b' if is_raw_string_start(b, i) => {
                let mut j = i + 1;
                if b[i] == b'b' {
                    j += 1;
                }
                let hashes = b[j..].iter().take_while(|&&c| c == b'#').count();
                let body = j + hashes + 1;
                let mut close = vec![b'"'];
                close.extend(std::iter::repeat_n(b'#', hashes));
                let end = b[body..]
                    .windows(close.len())
                    .position(|w| w == close.as_slice())
                    .map_or(b.len(), |p| body + p);
                if strings {
                    blank(&mut out, body, end);
                }
                i = end + close.len();
            }
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                if strings {
                    blank(&mut out, i + 1, j.min(b.len()));
                }
                i = j + 1;
            }
            b'\'' => {
                // A char literal ('x', '\n', '\u{1F600}') or a lifetime ('a, 'static).
                let rest = &src[i + 1..];
                let close = if let Some(escaped) = rest.strip_prefix('\\') {
                    escaped.find('\'').map(|p| p + 2)
                } else {
                    rest.chars()
                        .next()
                        .filter(|c| rest[c.len_utf8()..].starts_with('\''))
                        .map(char::len_utf8)
                };
                match close {
                    Some(len) => {
                        if strings {
                            blank(&mut out, i + 1, i + 1 + len);
                        }
                        i += len + 2;
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// `src` with its comments blanked and its strings kept (evidence such as "no-store" lives in strings).
fn without_comments(src: &str) -> String {
    String::from_utf8_lossy(&mask_with(src, false)).into_owned()
}

fn is_raw_string_start(b: &[u8], i: usize) -> bool {
    let ident_before = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
    if ident_before {
        return false;
    }
    let mut j = i;
    if b[j] == b'b' {
        // A byte string (b"..") is read as an ordinary string; only br".." is raw.
        j += 1;
    }
    if b.get(j) != Some(&b'r') {
        return false;
    }
    let hashes = b[j + 1..].iter().take_while(|&&c| c == b'#').count();
    b.get(j + 1 + hashes) == Some(&b'"')
}

/// Blanks every item under a `#[cfg(..)]` that names `test` outside `not(test)`: test modules,
/// test-only functions and routers behind `feature = "test-support"` together with `test`.
fn mask_test_items(masked: &mut [u8]) {
    let text = String::from_utf8_lossy(masked).into_owned();
    let mut from = 0;
    while let Some(at) = text[from..].find("#[cfg(").map(|p| from + p) {
        let open = at + 1;
        let Some(close) = matching(masked, open) else {
            break;
        };
        let predicate = without_not(&text[open..=close]);
        from = close + 1;
        if !has_word(&predicate, "test") {
            continue;
        }
        // The item: up to a ';' before any '{', or through the '{' block it opens.
        let mut j = close + 1;
        let end = loop {
            match masked.get(j) {
                None => break masked.len(),
                Some(b';') => break j + 1,
                Some(b'{') => break matching(masked, j).map_or(masked.len(), |c| c + 1),
                Some(_) => j += 1,
            }
        };
        for byte in &mut masked[at..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
        from = end;
    }
}

/// A cfg predicate with every `not(..)` group removed: `cfg(not(test))` and
/// `cfg(not(any(test, feature = ..)))` are production code.
fn without_not(predicate: &str) -> String {
    let mut out = predicate.to_owned();
    while let Some(at) = out.find("not(") {
        let open = at + 3;
        let end = matching(out.as_bytes(), open).map_or(out.len(), |c| c + 1);
        out.replace_range(at..end, "");
    }
    out
}

/// The index of the bracket closing the one at `open` (`(`, `[` or `{`), in masked text.
fn matching(masked: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (j, &c) in masked.iter().enumerate().skip(open) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

fn has_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        let ident = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !ident(before) && !ident(after)
    })
}

/// The names of the calls at the top level of a method router expression
/// (`get(h).layer(x)` -> `get`, `layer`; `axum::routing::get(h)` -> `get`).
fn top_level_calls(masked: &str) -> Vec<String> {
    let bytes = masked.as_bytes();
    let (mut depth, mut out) = (0i32, Vec::new());
    for (j, &c) in bytes.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' => {
                if depth == 0 && c == b'(' {
                    let name: String = masked[..j]
                        .trim_end()
                        .trim_end_matches(['>', ':', '<'])
                        .chars()
                        .rev()
                        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    if !name.is_empty() {
                        out.push(name);
                    }
                }
                depth += 1;
            }
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    out
}

/// Whether a method router (masked text) can answer GET. A router built elsewhere (a variable or
/// a helper call) counts as GET: the table must say how it travels.
fn answers_get(methods_masked: &str) -> bool {
    let calls = top_level_calls(methods_masked);
    calls.iter().any(|c| GET_METHODS.contains(&c.as_str()))
        || !calls.iter().any(|c| OTHER_METHODS.contains(&c.as_str()))
}

/// Every registration in one source file whose router can answer GET.
fn scan_source(file: &str, src: &str, consts: &Consts) -> Vec<Found> {
    let mut masked = mask(src);
    mask_test_items(&mut masked);
    let text = String::from_utf8_lossy(&masked).into_owned();
    if !has_word(&text, "Router") {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (dot, _) in text.match_indices('.') {
        let rest = &text[dot + 1..];
        let Some(call) = CALLS.iter().find(|call| {
            rest.starts_with(*call) && rest[call.len()..].trim_start().starts_with('(')
        }) else {
            continue;
        };
        let open = dot
            + 1
            + call.len()
            + (rest[call.len()..].len() - rest[call.len()..].trim_start().len());
        let Some(close) = matching(&masked, open) else {
            continue;
        };
        // Split the arguments at the first top-level comma.
        let mut depth = 0i32;
        let split = (open + 1..close).find(|&j| {
            match masked[j] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b',' if depth == 0 => return true,
                _ => {}
            }
            false
        });
        let collapse = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let squash = |s: &str| s.split_whitespace().collect::<String>();
        let (key, methods) = match (*call, split) {
            // axum's route, route_service, nest and nest_service take two arguments, fallback one.
            ("route" | "route_service" | "nest" | "nest_service", Some(split)) => {
                let methods_masked = text[split + 1..close].trim();
                // An HTTP client's `.route(url, true)` in a file that also builds a Router.
                if methods_masked == "true" || methods_masked == "false" {
                    continue;
                }
                if *call == "route" && !answers_get(methods_masked) {
                    continue;
                }
                let path = resolve(&squash(&src[open + 1..split]), consts);
                let key = match *call {
                    "nest" | "nest_service" => format!("{call}:{path}"),
                    _ => path,
                };
                (
                    key,
                    collapse(&src[split + 1..close])
                        .trim_end_matches(',')
                        .to_owned(),
                )
            }
            ("fallback" | "fallback_service", None) => (
                format!("{call}:{}", squash(&src[open + 1..close])),
                collapse(&src[open + 1..close]),
            ),
            _ => continue,
        };
        found.push(Found {
            call,
            key,
            methods,
            file: file.to_owned(),
            line: src[..dot].matches('\n').count() + 1,
        });
    }
    found
}

/// `&str` constants by name, from every crate's production sources; `None` when two crates give
/// one name different values (such a name is not resolved).
type Consts = BTreeMap<String, Option<String>>;

/// `const NAME: &str = "..";` (or `&'static str`) in `src`, test items excluded.
fn str_consts(src: &str, into: &mut Consts) {
    let mut masked = mask(src);
    mask_test_items(&mut masked);
    let text = String::from_utf8_lossy(&masked).into_owned();
    for (at, _) in text.match_indices("const ") {
        if at > 0 && text[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &text[at + 6..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let after = rest[name.len()..].trim_start();
        let Some(ty) = after.strip_prefix(':') else {
            continue;
        };
        let ty = ty.trim_start();
        let Some(value_at) = ["&str", "&'static str", "&' static str"]
            .iter()
            .find_map(|t| ty.strip_prefix(t))
            .and_then(|v| v.trim_start().strip_prefix('='))
            .map(|v| v.trim_start())
        else {
            continue;
        };
        if !value_at.starts_with('"') {
            continue;
        }
        // The literal's text, read from the source at the same offset.
        let start = text.len() - value_at.len() + 1;
        let Some(end) = text[start..].find('"').map(|p| start + p) else {
            continue;
        };
        if !text[end + 1..].trim_start().starts_with(';') {
            continue;
        }
        let value = src[start..end].to_owned();
        into.entry(name)
            .and_modify(|old| {
                if old.as_deref() != Some(value.as_str()) {
                    *old = None;
                }
            })
            .or_insert(Some(value));
    }
}

/// The path a route's first argument names: a literal, a constant (by its last path segment) or
/// a `format!` of constants with `{{`/`}}` escapes; anything else as `expr:<as written>`.
fn resolve(expr: &str, consts: &Consts) -> String {
    let bare = expr.trim_start_matches('&');
    if let Some(lit) = bare.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return lit.to_owned();
    }
    if let Some(template) = bare
        .strip_prefix("format!(\"")
        .and_then(|s| s.strip_suffix("\")"))
    {
        let (mut out, mut rest) = (String::new(), template);
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix("{{") {
                out.push('{');
                rest = r;
            } else if let Some(r) = rest.strip_prefix("}}") {
                out.push('}');
                rest = r;
            } else if let Some(r) = rest.strip_prefix('{') {
                let Some(close) = r.find('}') else {
                    return format!("expr:{expr}");
                };
                match consts.get(&r[..close]).cloned().flatten() {
                    Some(value) => out.push_str(&value),
                    None => return format!("expr:{expr}"),
                }
                rest = &r[close + 1..];
            } else {
                let c = rest.chars().next().unwrap_or_default();
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
        return out;
    }
    let name = bare.rsplit("::").next().unwrap_or(bare);
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && let Some(Some(value)) = consts.get(name)
    {
        return value.clone();
    }
    format!("expr:{expr}")
}

fn all_consts() -> Consts {
    let mut consts = Consts::new();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates_dir())
        .expect("read crates/")
        .filter_map(Result::ok)
    {
        rust_files(&entry.path().join("src"), &mut files);
    }
    for path in files.iter().filter(|p| !is_test_file(p)) {
        if let Ok(src) = std::fs::read_to_string(path) {
            str_consts(&src, &mut consts);
        }
    }
    consts
}

/// Problems with the evidence behind the Snapshot and NoStore classes (see the module docs).
fn evidence_problems(
    found: &[Found],
    server_rs: &str,
    read: impl Fn(&str) -> String,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (head, file) in WIRE_LAYERED {
        let layered = server_rs.find(head).is_some_and(|at| {
            let rest = &server_rs[at..];
            let end = rest[1..].find(".merge(").map_or(rest.len(), |p| p + 1);
            rest[..end]
                .split_whitespace()
                .collect::<String>()
                .contains(".layer(wire())")
        });
        if !layered {
            problems.push(format!(
                "{head}: not merged with .layer(wire()) in crates/goat2-host/src/server.rs"
            ));
        }
        let name = head
            .trim_end_matches('(')
            .rsplit("::")
            .next()
            .unwrap_or(head);
        if !read(file).contains(&format!("fn {name}(")) {
            problems.push(format!("{head}: {file} does not define fn {name}"));
        }
    }
    for f in found {
        let class = ROUTES
            .iter()
            .find(|(key, _)| *key == f.key)
            .map(|(_, c)| *c);
        match class {
            Some(Wire::Snapshot)
                if !f.methods.contains("http_wire::snapshot")
                    && !WIRE_LAYERED.iter().any(|(_, file)| *file == f.file) =>
            {
                problems.push(format!(
                    "{}:{}: {} is Snapshot but neither its route nor its router has the http_wire::snapshot layer",
                    f.file, f.line, f.key
                ));
            }
            Some(Wire::NoStore) => {
                // Outside comments: a comment saying no-store is not evidence.
                let src = without_comments(&read(&f.file));
                let says_no_store = src.contains("no-store")
                    || src.contains("attach_no_store")
                    || (src.contains("account_http::") && src.contains("json_response"));
                if !says_no_store {
                    problems.push(format!(
                        "{}:{}: {} is NoStore but {} never sets Cache-Control: no-store",
                        f.file, f.line, f.key, f.file
                    ));
                }
            }
            _ => {}
        }
    }
    problems
}

fn is_test_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    path.components().any(|c| c.as_os_str() == "tests")
        || name == "tests.rs"
        || name == "test_support.rs"
        || name.ends_with("_tests.rs")
        || name.starts_with("tests_")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The workspace's `crates/` folder.
fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .to_path_buf()
}

/// Every GET-capable registration in the host crates' production sources, sorted by file and line.
fn scan_host() -> Vec<Found> {
    let crates = crates_dir();
    let consts = all_consts();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&crates)
        .expect("read crates/")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == "goat2-host" || n.starts_with("goat2-host-"))
        })
        .collect();
    dirs.sort();
    let mut found = Vec::new();
    for dir in dirs {
        let mut files = Vec::new();
        rust_files(&dir.join("src"), &mut files);
        for path in files.iter().filter(|p| !is_test_file(p)) {
            let src = std::fs::read_to_string(path).expect("read source");
            let rel = path
                .strip_prefix(crates.parent().expect("repo root"))
                .expect("under the repo")
                .to_string_lossy()
                .replace('\\', "/");
            found.extend(scan_source(&rel, &src, &consts));
        }
    }
    found
}

/// What is wrong with the classification of `found` against `table`: unclassified registrations,
/// keys classified twice, and classes whose route no longer exists.
fn classification_problems(found: &[Found], table: &[(&str, Wire)]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut classes: BTreeMap<&str, Wire> = BTreeMap::new();
    for (key, class) in table {
        if classes.insert(key, *class).is_some() {
            problems.push(format!("{key}: classified twice in ROUTES"));
        }
        if let Wire::Exempt(reason) = class
            && reason.trim().len() < 12
        {
            problems.push(format!("{key}: Exempt needs a reason a reviewer can check"));
        }
    }
    for f in found {
        if !classes.contains_key(f.key.as_str()) {
            problems.push(format!(
                "{}:{}: GET route {} ({}) has no wire class: add it to ROUTES in crates/goat2-host-ws/tests/route_wire_classification.rs as Snapshot, NoStore, Stream, Media or Exempt(\"reason\")",
                f.file, f.line, f.key, f.methods
            ));
        }
    }
    for (key, _) in table {
        if !found.iter().any(|f| f.key == *key) {
            problems.push(format!(
                "{key}: classified in ROUTES but no such GET route exists any more; remove it"
            ));
        }
    }
    problems
}

#[test]
fn every_get_route_is_wire_classified() {
    let found = scan_host();
    // The scan must see the routers it is meant to guard (a path or scanner change that finds
    // nothing must not pass).
    assert!(found.len() >= 40, "only {} GET routes found", found.len());
    for must in [
        "/ws",
        "/diagnostics",
        "/api/assets/{token}/{name}",
        "/health",
        "/mesh/thread",
    ] {
        assert!(found.iter().any(|f| f.key == must), "scan missed {must}");
    }
    let root = crates_dir().parent().expect("repo root").to_path_buf();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap_or_default();
    let mut problems = classification_problems(&found, ROUTES);
    problems.extend(evidence_problems(
        &found,
        &read("crates/goat2-host/src/server.rs"),
        read,
    ));
    assert!(
        problems.is_empty(),
        "{} problem(s):\n{}",
        problems.len(),
        problems.join("\n")
    );
}

/// The scanner itself (the RED proof for the gate): a new GET route without a class fails, and
/// what is not a production GET route (POST only, comments, strings, an HTTP client's `.route`,
/// test-only items) is not asked for.
#[test]
fn a_new_get_route_without_a_class_fails() {
    let src = r##"
use axum::{Router, routing::{any, get, post}};
const DOC: &str = ".route(\"/in-a-string\", get(x))";
pub fn router(service: Svc) -> Router {
    Router::new()
        .route("/api/new/thing", get(read).post(write))
        .route("/api/new/write", post(write).options(preflight))
        .route(NEW_STREAM_PATH, any(stream))
        .route(&format!("{BASE}/{{token}}"), axum::routing::get(serve))
        .route_service("/mcp-like", service)
        // .route("/commented-out", get(x))
        .route("/built-elsewhere", routes::method_router())
        .route("/post-with-map", post(move |k| async move { map.get(&k) }))
}
fn client(http: &Http) { let _ = http.route(url, false); let c = '"'; let l: &'static str = "x"; let e = b""; let r = br#"}"#; }
#[cfg(test)]
mod tests {
    fn t() -> Router { Router::new().route("/test-only", get(x)) }
}
#[cfg(any(test, feature = "test-support"))]
pub fn test_router() -> Router { Router::new().route("/test-support-only", get(x)) }
#[cfg(not(test))]
fn prod() -> Router { Router::new().route("/not-test", get(x)) }
"##;
    let mut consts = Consts::new();
    str_consts(
        "pub const NEW_STREAM_PATH: &str = \"/api/new/stream\";\nconst BASE: &'static str = \"/base\";",
        &mut consts,
    );
    let found = scan_source("crates/goat2-host-x/src/lib.rs", src, &consts);
    let keys: Vec<&str> = found.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "/api/new/thing",
            "/api/new/stream",
            "/base/{token}",
            "/mcp-like",
            "/built-elsewhere",
            "/not-test",
        ]
    );
    assert_eq!(found[0].line, 6);
    // One class missing, one stale, one Exempt without a real reason.
    let table = [
        ("/api/new/thing", Wire::Snapshot),
        ("/api/new/stream", Wire::Stream),
        ("/base/{token}", Wire::Media),
        ("/mcp-like", Wire::Exempt("x")),
        ("/built-elsewhere", Wire::NoStore),
        ("/gone", Wire::NoStore),
    ];
    let problems = classification_problems(&found, &table);
    assert_eq!(problems.len(), 3, "{problems:#?}");
    assert!(problems[0].starts_with("/mcp-like: Exempt needs a reason"));
    assert!(
        problems[1].contains("GET route /not-test "),
        "{}",
        problems[1]
    );
    assert!(problems[2].starts_with("/gone: classified in ROUTES but no such GET route"));
    // An unresolvable path stays as written; a constant two crates define differently is not guessed.
    str_consts("const BASE: &str = \"/other\";", &mut consts);
    assert_eq!(
        resolve("&format!(\"{BASE}/x\")", &consts),
        "expr:&format!(\"{BASE}/x\")"
    );
    assert_eq!(
        resolve("crate::NEW_STREAM_PATH", &consts),
        "/api/new/stream"
    );
}

/// A Snapshot class needs the layer on the route or on its router's merge in server.rs; a NoStore
/// class needs a no-store in the defining file.
#[test]
fn a_snapshot_or_no_store_class_without_evidence_fails() {
    let found = |key: &str, file: &str, methods: &str| Found {
        call: "route",
        key: key.to_owned(),
        methods: methods.to_owned(),
        file: file.to_owned(),
        line: 1,
    };
    let rows = [
        // Real classes from ROUTES, placed where their evidence is missing.
        found(
            "/diagnostics",
            "crates/goat2-host-ws/src/ws/mod.rs",
            "get(get_diagnostics)",
        ),
        found(
            "/api/account/status",
            "crates/goat2-host-ws/src/elsewhere.rs",
            "get(x)",
        ),
    ];
    let server =
        "fleet_control_router(host).layer(wire())\n.merge(crate::remote_links::debug_router(l))";
    let read = |file: &str| match file {
        "crates/goat2-host-core/src/control/fleet_http.rs" => {
            "pub fn fleet_control_router(".to_owned()
        }
        "crates/goat2-host-mesh/src/remote_links.rs" => "pub fn debug_router(".to_owned(),
        _ => "Json(body)".to_owned(),
    };
    let problems = evidence_problems(&rows, server, read);
    assert_eq!(problems.len(), 3, "{problems:#?}");
    assert!(problems[0].starts_with("crate::remote_links::debug_router(: not merged"));
    assert!(problems[1].contains("/diagnostics is Snapshot but"));
    assert!(problems[2].contains("/api/account/status is NoStore but"));
}
