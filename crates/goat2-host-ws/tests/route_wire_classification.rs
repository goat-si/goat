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
//! - [Wire::Media]: binary media with its own validators (`ETag` / `304`, `Range`); a content-addressed
//!   source may answer `IMMUTABLE_CACHE_CONTROL` (P14-2), a file that can change under its URL revalidates.
//! - [Wire::Immutable]: every URL names bytes that never change (a write-once name), so the route answers
//!   `http_wire::IMMUTABLE_CACHE_CONTROL` (`private, max-age=31536000, immutable`); the defining file must use it.
//! - [Wire::Exempt]: left as it is on purpose, with the reason.
//!
//! Immutable caching is locked the other way too ([immutable_problems]): a production file of the host
//! crates that sends `IMMUTABLE_CACHE_CONTROL` must define a GET route classified `Immutable` or `Media`,
//! and an `immutable` directive is spelled out (in any string literal, any case) only where the value is
//! defined ([IMMUTABLE_DEFINITION]). A mutable or auth-varying route therefore cannot start answering
//! `immutable` without changing its class here. Which answers of the `Media` asset route carry it (its
//! content-addressed sources only) is a run-time decision this scan cannot see: it is locked by
//! `crates/goat2-host-assets/src/assets/cache_policy_tests.rs` and wire row #29.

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
    Immutable,
    Exempt(&'static str),
}

/// The class of every GET route, keyed by its path: a string literal, a `&str` constant or a
/// `format!` of constants resolved to the path string (otherwise the expression as written,
/// whitespace removed, after `expr:`). The same path in two routers (a UI and a phone or peer
/// router) shares one class.
const ROUTES: &[(&str, Wire)] = &[
    // UI, phone and peer WebSockets: frames are budgeted by tests/wire_budget.rs.
    ("/ws", Wire::Stream),
    ("/ws/control/media", Wire::Stream),
    ("/ws/device-stream", Wire::Stream),
    // The Android companion app, on the local server and on the paired-phone router.
    ("/android-bridge/v1", Wire::Stream),
    ("/api/device-hub/vendor/serve-emu/ws", Wire::Stream),
    ("/ws/speech/{session_id}", Wire::Stream),
    ("/ws/speech/live/{session_id}", Wire::Stream),
    ("/ws/speech/live/v2/{session_id}", Wire::Stream),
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
    ("/api/computer-use/stage/foreground", Wire::Stream),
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
    // Asset files: strong ETag, 304 and Range (wire_budget media rows); content-addressed sources (thread
    // blobs, icons) answer immutable, workspace and host files revalidate (P14-2).
    ("/api/assets/{token}/{name}", Wire::Media),
    // A theme's picture: immutable by its random key, no-store with the token alone.
    ("/api/appearance/themes/{theme_id}/background", Wire::Media),
    ("/api/appearance/themes/open-vsx/search", Wire::NoStore),
    // Write-once `av_<uuid>` names: immutable (P14-2).
    ("/api/bots/avatars/{filename}", Wire::Immutable),
    // no-store: secrets, tokens, per-request state, one-shot reads (snapshot passes them through).
    ("/api/artifacts/render/{token}/{slug}", Wire::NoStore),
    // The listener guests of a shared artifact reach (artifact_shares/listener.rs): its three routes
    // answer no-store, refusals too, because a link can end at any time.
    ("/share/artifact", Wire::NoStore),
    ("/api/artifacts/shared/open", Wire::NoStore),
    ("/api/artifacts/shared/view/{ticket}", Wire::NoStore),
    ("/api/browser/chrome-bridge/status", Wire::NoStore),
    ("/api/browser/chrome-bridge/extension.zip", Wire::NoStore),
    ("/api/browser/chrome-bridge/ws", Wire::NoStore),
    ("/api/providers/aside/diagnostics", Wire::NoStore),
    ("/api/providers/aside/goat-tools", Wire::NoStore),
    ("/api/connectors/snapshot", Wire::NoStore),
    ("/api/gateway/outbound-webhooks", Wire::NoStore),
    (
        "/api/gateway/outbound-webhooks/{id}/deliveries",
        Wire::NoStore,
    ),
    ("/api/connectors/bots", Wire::NoStore),
    ("/api/connectors/templates", Wire::NoStore),
    ("/api/connectors/google-workspace-marks", Wire::NoStore),
    ("/peer/connectors/snapshot", Wire::NoStore),
    (
        "/api/threads/{thread_id}/code-cell-scripts/{blob_id}",
        Wire::NoStore,
    ),
    ("/s/{token}", Wire::NoStore),
    // B-08 external bot API: replies and refusals per caller, never cached.
    ("/v1/bots/{bot_id}/messages", Wire::NoStore),
    // Isolated webhook listener GET address-verification challenges: no-store layer on every response.
    ("/v1/hooks/{webhook_id}", Wire::NoStore),
    ("/v1/hooks/{webhook_id}/{secret}", Wire::NoStore),
    ("/api/device/state", Wire::NoStore),
    (
        "/api/threads/{thread_id}/computer-use/final-frame",
        Wire::NoStore,
    ),
    ("/api/device/physical-ios/devices", Wire::NoStore),
    ("/api/device/physical-ios/{udid}/screenshot", Wire::NoStore),
    (
        "/api/device-hub/vendor/serve-sim/api/screenshot",
        Wire::NoStore,
    ),
    (
        "/api/device-hub/vendor/serve-emu/api/screenshot",
        Wire::NoStore,
    ),
    ("/api/device/physical-ios/agent-token", Wire::NoStore),
    ("/api/device/physical-ios/input-ticket", Wire::NoStore),
    ("/api/account/status", Wire::NoStore),
    ("/api/account/pending", Wire::NoStore),
    ("/api/account/denied", Wire::NoStore),
    ("/api/account/replace-device/status", Wire::NoStore),
    ("/api/account/web-sessions", Wire::NoStore),
    ("/api/account/phone/bind-sign-key/pending", Wire::NoStore),
    ("/api/account/phone-admits", Wire::NoStore),
    ("/api/account/room-key", Wire::NoStore),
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
    ("/api/speech/live/providers", Wire::NoStore),
    (
        "/api/speech/live/providers/{provider}/voices",
        Wire::NoStore,
    ),
    ("/api/pen/pair/result", Wire::NoStore),
    ("/api/apps/export/{app_id}", Wire::NoStore),
    ("/api/apps/files/{app_id}/{*path}", Wire::NoStore),
    ("/api/control/approvals", Wire::NoStore),
    ("/api/control/proofs/{thread_id}", Wire::NoStore),
    (
        "/api/control/proofs/{thread_id}/frames/{frame_ref}",
        Wire::NoStore,
    ),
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
        "/healthz",
        Wire::Exempt(
            "isolated webhook listener liveness probe (GOAT2_WEBHOOK_LISTEN_ADDR): a fixed 48-byte JSON body",
        ),
    ),
    (
        "fallback:not_found",
        Wire::Exempt(
            "isolated webhook listener: an empty 404 for every path and method it does not serve",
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
        Wire::Exempt("speech status for the voice UI, small JSON; not behind http_wire yet"),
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
    (
        "/api/speech/live/capabilities",
        Wire::Exempt(
            "live voice transport capabilities for the Live button and voice settings, small JSON; not behind http_wire yet",
        ),
    ),
    (
        "/api/speech/live/v2/capabilities",
        Wire::Exempt(
            "small media readiness response checked before Live v2 negotiation on the UI and phone routers",
        ),
    ),
];

/// Routers `crates/goat2-host/src/server.rs` merges with `.layer(wire())` and that hold Snapshot
/// routes: the head of the merged expression in server.rs, and the file that defines it.
const WIRE_LAYERED: &[(&str, &str)] = &[
    (
        "fleet_control_router(",
        "crates/goat2-host-control-runtime/src/control/fleet_http.rs",
    ),
    (
        "crate::remote_links::debug_router(",
        "crates/goat2-host-mesh/src/remote_links.rs",
    ),
];

/// The one production file that spells out the immutable Cache-Control value
/// (`goat2_host_assets::assets::IMMUTABLE_CACHE_CONTROL`, re-exported as `http_wire::IMMUTABLE_CACHE_CONTROL`).
const IMMUTABLE_DEFINITION: &str = "crates/goat2-host-assets/src/assets/http.rs";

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
    for (from, to) in test_item_ranges(masked) {
        for byte in &mut masked[from..to] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
}

/// The byte ranges [mask_test_items] blanks, read from masked text.
fn test_item_ranges(masked: &[u8]) -> Vec<(usize, usize)> {
    let text = String::from_utf8_lossy(masked).into_owned();
    let mut ranges = Vec::new();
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
        ranges.push((at, end));
        from = end;
    }
    ranges
}

/// `src` as production code with its strings: comments and test items blanked, `use` items dropped (a
/// re-export names a value without sending it).
fn production_code(src: &str) -> String {
    let mut kept = mask_with(src, false);
    for (from, to) in test_item_ranges(&mask(src)) {
        for byte in &mut kept[from..to] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    let text = String::from_utf8_lossy(&kept).into_owned();
    let mut out = String::with_capacity(text.len());
    let mut in_use = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if !in_use {
            in_use = ["use ", "pub use ", "pub(crate) use ", "pub(super) use "]
                .iter()
                .any(|start| trimmed.starts_with(start));
        }
        if in_use {
            in_use = !line.contains(';');
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The string literals of `src`'s production code (comments and test items left out), as written. [mask]
/// keeps each literal's quotes and blanks its body, so the quotes pair up around the bodies.
fn production_literals(src: &str) -> Vec<String> {
    let masked = mask(src);
    let tests = test_item_ranges(&masked);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = masked[from..]
        .iter()
        .position(|&b| b == b'"')
        .map(|p| from + p)
    {
        let Some(close) = masked[open + 1..]
            .iter()
            .position(|&b| b == b'"')
            .map(|p| open + 1 + p)
        else {
            break;
        };
        if !tests
            .iter()
            .any(|(start, end)| (*start..*end).contains(&open))
        {
            out.push(src[open + 1..close].to_owned());
        }
        from = close + 1;
    }
    out
}

/// Whether a string literal holds an `immutable` Cache-Control directive (one comma-separated item, any case).
fn spells_immutable(literal: &str) -> bool {
    literal
        .split(',')
        .any(|item| item.trim().eq_ignore_ascii_case("immutable"))
}

/// Problems with immutable caching (P14-2, see the module docs): the value spelled out outside
/// [IMMUTABLE_DEFINITION], a file that sends it without a GET route classified `Immutable` or `Media`, and
/// an `Immutable` route whose file does not send it. `files` are (repo-relative path, source).
fn immutable_problems(found: &[Found], files: &[(String, String)]) -> Vec<String> {
    let class_of = |key: &str| ROUTES.iter().find(|(k, _)| *k == key).map(|(_, c)| *c);
    let mut problems = Vec::new();
    let mut senders = Vec::new();
    for (file, src) in files {
        let code = production_code(src);
        // An alias would hide the constant from the scan below.
        if without_comments(src).contains("IMMUTABLE_CACHE_CONTROL as ") {
            problems.push(format!(
                "{file}: aliases IMMUTABLE_CACHE_CONTROL; use it by its name"
            ));
        }
        let spelled = production_literals(src)
            .iter()
            .any(|literal| spells_immutable(literal));
        if spelled && file != IMMUTABLE_DEFINITION {
            problems.push(format!(
                "{file}: spells out an immutable Cache-Control; send http_wire::IMMUTABLE_CACHE_CONTROL from a route classified Immutable or Media"
            ));
        }
        if spelled || has_word(&code, "IMMUTABLE_CACHE_CONTROL") {
            senders.push(file.as_str());
        }
    }
    for file in &senders {
        let allowed = found.iter().any(|f| {
            f.file == *file && matches!(class_of(&f.key), Some(Wire::Immutable | Wire::Media))
        });
        if !allowed {
            problems.push(format!(
                "{file}: sends IMMUTABLE_CACHE_CONTROL but defines no GET route classified Immutable or Media"
            ));
        }
    }
    for f in found {
        if class_of(&f.key) == Some(Wire::Immutable) && !senders.contains(&f.file.as_str()) {
            problems.push(format!(
                "{}:{}: {} is Immutable but {} never sends IMMUTABLE_CACHE_CONTROL",
                f.file, f.line, f.key, f.file
            ));
        }
    }
    problems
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
    scan_routes(file, src, consts, true)
}

/// The registrations in one source file: those that can answer GET, or the other ones.
fn scan_routes(file: &str, src: &str, consts: &Consts, get: bool) -> Vec<Found> {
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
                if get != (*call != "route" || answers_get(methods_masked)) {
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
            ("fallback" | "fallback_service", None) if get => (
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
        let class = ROUTES.iter().find(|r| r.0 == f.key).map(|r| r.1);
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
            Some(Wire::NoStore) if !says_no_store(&read(&f.file)) => {
                problems.push(format!(
                    "{}:{}: {} is NoStore but {} never sets Cache-Control: no-store",
                    f.file, f.line, f.key, f.file
                ));
            }
            _ => {}
        }
    }
    problems
}

/// Whether a file sets Cache-Control: no-store, outside comments.
fn says_no_store(src: &str) -> bool {
    let src = without_comments(src);
    ["no-store", "no_store"].iter().any(|set| src.contains(set))
        || (src.contains("account_http::") && src.contains("json_response"))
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

/// The host crates' production source files as (repo-relative path, source), sorted.
fn host_files() -> Vec<(String, String)> {
    let crates = crates_dir();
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
    let mut out = Vec::new();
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
            out.push((rel, src));
        }
    }
    out
}

/// Every GET-capable registration in the host crates' production sources, sorted by file and line.
fn scan_host(files: &[(String, String)]) -> Vec<Found> {
    let consts = all_consts();
    files
        .iter()
        .flat_map(|(rel, src)| scan_source(rel, src, &consts))
        .collect()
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
    let files = host_files();
    let found = scan_host(&files);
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
    problems.extend(immutable_problems(&found, &files));
    let (count, list) = (problems.len(), problems.join("\n"));
    assert!(problems.is_empty(), "{count} problem(s):\n{list}");
}

/// Routes that only take writes, in files that never set no-store, with the reason why neither side carries a secret.
const WRITES_WITHOUT_NO_STORE: &[(&str, &str)] = &[
    ("/api/fleet/complete-drain", MACHINE_IDS),
    ("/api/fleet/cordon", MACHINE_IDS),
    ("/api/fleet/decommission", MACHINE_IDS),
    ("/api/fleet/drain", MACHINE_IDS),
    ("/api/fleet/hide", MACHINE_IDS),
    ("/api/fleet/home", MACHINE_IDS),
    ("/api/fleet/home/step-down", MACHINE_IDS),
    ("/api/fleet/uncordon", MACHINE_IDS),
    ("/api/fleet/unhide", MACHINE_IDS),
    ("/api/fleet/voters", MACHINE_IDS),
    ("/debug/mesh/remove", "test hosts only: names a machine"),
    ("/debug/overflow", "test hosts only: no body"),
];
const MACHINE_IDS: &str = "machine ids and flags in, their state out";

/// A route that takes or returns a secret answers no-store. Most of them only take writes, so ROUTES misses them.
#[test]
fn every_write_route_answers_no_store_or_carries_no_secret() {
    let consts = all_consts();
    let files = host_files();
    let mut without = BTreeMap::new();
    let mut seen = 0;
    for (rel, src) in &files {
        let writes = scan_routes(rel, src, &consts, false);
        seen += writes.len();
        if !says_no_store(src) {
            without.extend(writes.into_iter().map(|f| (f.key, f.file)));
        }
    }
    assert!(seen >= 40, "only {seen} write routes found");
    let listed: BTreeMap<_, _> = WRITES_WITHOUT_NO_STORE.iter().copied().collect();
    let new: Vec<_> = without
        .iter()
        .filter(|(key, _)| !listed.contains_key(key.as_str()))
        .collect();
    assert!(
        new.is_empty(),
        "set no-store, or say why no secret passes: {new:#?}"
    );
    let gone: Vec<_> = listed
        .keys()
        .filter(|key| !without.contains_key(**key))
        .collect();
    assert!(gone.is_empty(), "no longer needed: {gone:?}");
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
        "crates/goat2-host-control-runtime/src/control/fleet_http.rs" => {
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

/// Immutable caching only where the table allows it (P14-2): a file that spells the value out, a file that
/// sends it from routes of another class, and an Immutable route that does not send it all fail; a
/// re-export, a comment, a test item and an unrelated "immutable" string do not count.
#[test]
fn immutable_caching_outside_an_immutable_or_media_class_fails() {
    let found = |key: &str, file: &str| Found {
        call: "route",
        key: key.to_owned(),
        methods: "get(x)".to_owned(),
        file: file.to_owned(),
        line: 1,
    };
    let rows = [
        // Real classes from ROUTES, in synthetic files.
        found(
            "/api/assets/{token}/{name}",
            "crates/goat2-host-x/src/media.rs",
        ),
        found(
            "/api/media-gen/file/{token}",
            "crates/goat2-host-x/src/library.rs",
        ),
        found(
            "/api/bots/avatars/{filename}",
            "crates/goat2-host-x/src/avatars.rs",
        ),
        found("/diagnostics", "crates/goat2-host-x/src/spelled.rs"),
    ];
    let file = |path: &str, src: &str| (path.to_owned(), src.to_owned());
    let files = [
        // Media sending the constant: allowed.
        file(
            "crates/goat2-host-x/src/media.rs",
            "fn cc(i: bool) -> &'static str { if i { IMMUTABLE_CACHE_CONTROL } else { \"private, max-age=3600\" } }",
        ),
        // A NoStore route's file sending it: refused.
        file(
            "crates/goat2-host-x/src/library.rs",
            "fn h() { r.header(CACHE_CONTROL, crate::http_wire::IMMUTABLE_CACHE_CONTROL); }",
        ),
        // The Immutable route's file without it: refused.
        file(
            "crates/goat2-host-x/src/avatars.rs",
            "// sends private, max-age=31536000, immutable\nfn h() { r.header(CACHE_CONTROL, \"private, max-age=60\"); }",
        ),
        // The value spelled out (and from a Snapshot route): refused twice.
        file(
            "crates/goat2-host-x/src/spelled.rs",
            "fn h() { r.header(\"cache-control\", \"public, max-age=600, immutable\"); }",
        ),
        // Split, cased and multi-line spellings count too (from a file without routes: refused twice).
        file(
            "crates/goat2-host-x/src/split.rs",
            "const A: &str = concat!(\"private, max-age=60, \", \"Immutable\");\nconst B: &str = \"private,\n    IMMUTABLE\";",
        ),
        // Not sending: a re-export, a test item, an unrelated string.
        file(
            "crates/goat2-host-x/src/quiet.rs",
            "pub use goat2_host_assets::assets::{\n    IMMUTABLE_CACHE_CONTROL,\n};\nconst M: &str = \"an immutable signing key\";\n#[cfg(test)]\nmod tests { const C: &str = \"private, max-age=31536000, immutable\"; }",
        ),
    ];
    let problems = immutable_problems(&rows, &files);
    assert_eq!(problems.len(), 6, "{problems:#?}");
    assert!(problems[0].starts_with("crates/goat2-host-x/src/spelled.rs: spells out"));
    assert!(problems[1].starts_with("crates/goat2-host-x/src/split.rs: spells out"));
    assert!(
        problems[2]
            .starts_with("crates/goat2-host-x/src/library.rs: sends IMMUTABLE_CACHE_CONTROL but")
    );
    assert!(
        problems[3]
            .starts_with("crates/goat2-host-x/src/spelled.rs: sends IMMUTABLE_CACHE_CONTROL but")
    );
    assert!(
        problems[4]
            .starts_with("crates/goat2-host-x/src/split.rs: sends IMMUTABLE_CACHE_CONTROL but")
    );
    assert!(problems[5].contains("/api/bots/avatars/{filename} is Immutable but"));
    // Each literal on its own: a sentence that mentions the word is not a directive.
    assert!(spells_immutable(" Immutable "));
    assert!(!spells_immutable(
        "an immutable approval signing key; re-pair to rotate"
    ));
    // An alias hides the constant: refused.
    let aliased = [file(
        "crates/goat2-host-x/src/media.rs",
        "use crate::http_wire::IMMUTABLE_CACHE_CONTROL as FOREVER;\nfn cc() -> &'static str { FOREVER }",
    )];
    let problems = immutable_problems(&rows, &aliased);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("aliases IMMUTABLE_CACHE_CONTROL")),
        "{problems:#?}"
    );
}
