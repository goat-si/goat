//! Antigravity's lazy `call_mcp_tool` proxy names GOAT's tools by any spelling GOAT's MCP server
//! accepts (`goat2_host_mcp_catalog::entry`: path, name, `goat_<path>`). The approval identity must
//! read each of them as the tool the server runs: a screen call is a screen approval (never an
//! ordinary goat_call that would skip the screen identity), a non-screen call is identified, and
//! anything that does not name GOAT's own `goat` server stays refused.
//!
//! Each case runs the three sources the driver compares (shared_requests.rs): the permission's
//! `toolCall`, the raw record of updates, and the projector's call after Antigravity normalization.

use goat2_engine_acp::agents::antigravity_protocol::normalize_session_update;
use goat2_engine_acp::approval_identity::{
    CallRecords, Resolution, UNRESOLVED_GOAT_CALL_REASON, claim_of, claim_of_payload, resolve,
};
use goat2_engine_acp::items::ToolState;
use serde_json::{Value, json};

const CANARY: &str = "SOURCE_CANARY_screen";

/// The resolution and the normalized update the projector tracks.
fn approve(call: Value) -> (Resolution, Value) {
    let mut started = call.clone();
    started["sessionUpdate"] = json!("tool_call");
    started["toolCallId"] = json!("c1");
    let mut permission = call;
    permission["toolCallId"] = json!("c1");
    let mut records = CallRecords::default();
    records.observe("s", &started, |t| t);
    let record = records.view("s", "c1");
    let normalized = normalize_session_update(json!({"sessionId":"s", "update":started}));
    let mut tracked = ToolState::default();
    tracked.merge(&normalized["update"]);
    let resolution = resolve(
        Some("c1"),
        &claim_of_payload(&permission, |t| t),
        record.as_ref(),
        Some(&claim_of(&tracked)),
    );
    (resolution, normalized["update"].clone())
}

fn proxy(server: &str, tool: &str, arguments: Value) -> Value {
    json!({"name":"call_mcp_tool", "kind":"execute", "title":format!("MCP Tool {tool}"),
        "rawInput":{"ServerName":server, "ToolName":tool, "Arguments":arguments}})
}

fn identified<'a>(
    label: &str,
    resolution: &'a Resolution,
) -> (&'a str, &'a str, Option<&'a str>, bool) {
    match resolution {
        Resolution::Identified(id) => (
            id.server.as_str(),
            id.tool.as_str(),
            id.target.as_deref(),
            id.is_screen(),
        ),
        other => panic!("{label}: not identified: {other:?}"),
    }
}

#[test]
fn every_server_spelling_of_the_screen_tool_is_a_screen_approval() {
    let screen_args = || json!({"title":"A-Gate: Plan Audit", "code":CANARY});
    let routed = |path: Value| json!({"path":path, "args":{"code":CANARY}});
    for (label, call) in [
        ("direct", proxy("goat", "goat_screen_run", screen_args())),
        ("path as tool", proxy("goat", "screen.run", screen_args())),
        (
            "goat_call",
            proxy("goat", "goat_call", routed(json!("screen.run"))),
        ),
        (
            "goat_call to tool name",
            proxy("goat", "goat_call", routed(json!("goat_screen_run"))),
        ),
        (
            "surface.call",
            proxy("goat", "surface.call", routed(json!("screen.run"))),
        ),
        (
            "goat_surface_call",
            proxy("goat", "goat_surface_call", routed(json!("screen.run"))),
        ),
        (
            "eager goat_call to tool name",
            json!({"title":"Run mcp_goat_goat_call?", "rawInput":routed(json!("goat_screen_run"))}),
        ),
    ] {
        let (resolution, normalized) = approve(call);
        let (server, _, _, screen) = identified(label, &resolution);
        assert!(screen && server == "goat", "{label}: {resolution:?}");
        assert_eq!(
            normalized["name"], "goat_screen_run",
            "{label}: {normalized}"
        );
        assert!(
            !normalized.to_string().contains(CANARY),
            "{label}: {normalized}"
        );
    }
}

#[test]
fn server_dispatcher_spellings_route_like_goat_call() {
    for tool in ["goat_call", "surface.call", "goat_surface_call"] {
        let (resolution, normalized) = approve(proxy(
            "goat",
            tool,
            json!({"path":"task.create", "args":{"title":"A-Gate: Plan Audit", "task":"t"}}),
        ));
        assert_eq!(
            identified(tool, &resolution),
            ("goat", "goat_call", Some("task.create"), false),
            "{tool}"
        );
        assert_ne!(
            normalized["name"], "goat_screen_run",
            "{tool}: {normalized}"
        );
        // No target: it could be screen.run, so it is refused as an unresolved goat_call.
        let (resolution, _) = approve(proxy("goat", tool, json!({"limit":15, "code":CANARY})));
        assert_eq!(
            resolution,
            Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON),
            "{tool}"
        );
    }
}

#[test]
fn screen_calls_that_do_not_name_goats_own_server_stay_refused() {
    let screen = || json!({"code":CANARY});
    let routed = || json!({"path":"screen.run", "args":{"code":CANARY}});
    for (label, call) in [
        ("cased server", proxy("Goat", "goat_screen_run", screen())),
        (
            "prefixed server",
            proxy("goat-thr_1", "goat_screen_run", screen()),
        ),
        (
            "other server",
            proxy("mcp_goat", "goat_screen_run", screen()),
        ),
        (
            "other server dispatcher",
            proxy("other", "goat_call", routed()),
        ),
        (
            "other server surface.call",
            proxy("other", "surface.call", routed()),
        ),
        (
            "unknown qualified tool",
            proxy("goat", "mcp_goat_goat_screen_run", screen()),
        ),
        (
            "unknown qualified dispatcher",
            proxy("goat", "mcp_goat_goat_call", routed()),
        ),
    ] {
        let (resolution, _) = approve(call);
        assert!(
            matches!(resolution, Resolution::Refused(_)),
            "{label}: {resolution:?}"
        );
    }
}

#[test]
fn server_dispatcher_spellings_to_code_run_are_code_mode_without_their_source() {
    for tool in ["goat_call", "surface.call", "goat_surface_call"] {
        let (resolution, normalized) = approve(proxy(
            "goat",
            tool,
            json!({"path":"code.run", "args":{"title":"Sum", "code":CANARY}}),
        ));
        match &resolution {
            Resolution::Identified(id) => assert!(id.is_code_run(), "{tool}: {id:?}"),
            other => panic!("{tool}: not identified: {other:?}"),
        }
        assert_eq!(normalized["name"], "goat_run", "{tool}: {normalized}");
        assert!(
            !normalized.to_string().contains(CANARY),
            "{tool}: {normalized}"
        );
    }
}
