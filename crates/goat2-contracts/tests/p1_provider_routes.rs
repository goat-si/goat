//! P1 backlog 2026-12-03 (lane goat2_fleet_health): host_status carries each provider instance's route health,
//! whether it reaches the model endpoint it routes through. Contract first; the host probe comes in a later slice.
use goat2_contracts::*;
use serde_json::{Value, json};

const WITH_ROUTES: &str = include_str!("fixtures/host_frame/host_status_provider_routes.json");

fn routes(frame: &HostFrame) -> &[ProviderRouteHealth] {
    let HostFrame::HostStatus {
        provider_routes, ..
    } = frame
    else {
        panic!("host_status")
    };
    provider_routes
}

fn with_routes(routes: Value) -> Value {
    let mut frame: Value = serde_json::from_str(WITH_ROUTES).unwrap();
    frame["providerRoutes"] = routes;
    frame
}

fn route(id: &str) -> Value {
    json!({"providerInstanceId": id, "state": "ok", "checkedAt": "2026-12-04T15:00:00Z"})
}

/// A host before the field (and one with nothing to say) sends no key; it reads back empty and writes no key.
#[test]
fn host_status_without_routes_keeps_todays_bytes() {
    let frame: HostFrame =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    assert!(routes(&frame).is_empty());
    assert!(
        !serde_json::to_string(&frame)
            .unwrap()
            .contains("providerRoutes")
    );
}

#[test]
fn provider_routes_round_trip_and_match_the_schema() {
    let frame: HostFrame = serde_json::from_str(WITH_ROUTES).unwrap();
    let got = routes(&frame);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].provider_instance_id.as_str(), "codex");
    assert_eq!(got[0].state, ProviderRouteState::Unreachable);
    assert_eq!(
        got[0].reason.as_deref(),
        Some("model proxy at 127.0.0.1:8317 refused the connection")
    );
    assert_eq!(got[1].state, ProviderRouteState::Ok);
    assert_eq!(got[1].reason, None);
    let written = serde_json::to_value(&frame).unwrap();
    assert_eq!(written, serde_json::from_str::<Value>(WITH_ROUTES).unwrap());
    let schema = codegen::schema_value::<HostFrame>();
    let validator = jsonschema::validator_for(&schema).expect("compile HostFrame schema");
    assert!(
        validator.is_valid(&written),
        "fixture must match the HostFrame schema"
    );
}

/// An unknown state from a newer host stays readable (open enum).
#[test]
fn an_unknown_route_state_is_kept() {
    let mut r = route("codex");
    r["state"] = json!("degraded");
    let frame: HostFrame = serde_json::from_value(with_routes(json!([r]))).unwrap();
    assert_eq!(
        routes(&frame)[0].state,
        ProviderRouteState::Unknown("degraded".into())
    );
    assert_eq!(
        serde_json::to_value(&frame).unwrap()["providerRoutes"][0]["state"],
        "degraded"
    );
}

/// "unknown" is a known state (the host could not tell), distinct from a state this client does not know.
#[test]
fn unknown_on_the_wire_is_the_undetermined_state() {
    let mut r = route("codex");
    r["state"] = json!("unknown");
    let frame: HostFrame = serde_json::from_value(with_routes(json!([r]))).unwrap();
    assert_eq!(routes(&frame)[0].state, ProviderRouteState::Undetermined);
}

#[test]
fn bad_provider_routes_are_refused() {
    let mut empty_reason = route("codex");
    empty_reason["reason"] = json!("   ");
    let mut two_lines = route("codex");
    two_lines["reason"] = json!("a\nb");
    let mut null_reason = route("codex");
    null_reason["reason"] = Value::Null;
    let mut long_reason = route("codex");
    long_reason["reason"] = json!("x".repeat(501));
    let mut bad_time = route("codex");
    bad_time["checkedAt"] = json!("yesterday");
    let mut no_time = route("codex");
    no_time.as_object_mut().unwrap().remove("checkedAt");
    let too_many: Vec<Value> = (0..=MAX_PROVIDER_ROUTES)
        .map(|i| route(&format!("p{i}")))
        .collect();
    for (name, routes) in [
        ("empty list (omit the key instead)", json!([])),
        ("null list", Value::Null),
        ("blank reason", json!([empty_reason])),
        ("two-line reason", json!([two_lines])),
        ("null reason", json!([null_reason])),
        ("501-char reason", json!([long_reason])),
        ("checkedAt not RFC 3339", json!([bad_time])),
        ("checkedAt missing", json!([no_time])),
        (
            "duplicate instance",
            json!([route("codex"), route("codex")]),
        ),
        ("65 routes", json!(too_many)),
    ] {
        assert!(
            serde_json::from_value::<HostFrame>(with_routes(routes)).is_err(),
            "{name} must be refused"
        );
    }
    let at_cap: Vec<Value> = (0..MAX_PROVIDER_ROUTES)
        .map(|i| route(&format!("p{i}")))
        .collect();
    assert_eq!(
        routes(&serde_json::from_value::<HostFrame>(with_routes(json!(at_cap))).unwrap()).len(),
        MAX_PROVIDER_ROUTES
    );
}

/// The host can never write what its own reader refuses: duplicate instances and an over-long list.
#[test]
fn the_writer_refuses_what_the_reader_refuses() {
    let frame: HostFrame = serde_json::from_str(WITH_ROUTES).unwrap();
    let HostFrame::HostStatus {
        provider_routes, ..
    } = &frame
    else {
        panic!("host_status")
    };
    let mut duplicate = frame.clone();
    if let HostFrame::HostStatus {
        provider_routes: r, ..
    } = &mut duplicate
    {
        r.push(provider_routes[0].clone());
    }
    assert!(
        serde_json::to_value(&duplicate).is_err(),
        "duplicate instance must not serialize"
    );
    let mut too_many = frame.clone();
    if let HostFrame::HostStatus {
        provider_routes: r, ..
    } = &mut too_many
    {
        *r = (0..=MAX_PROVIDER_ROUTES)
            .map(|i| ProviderRouteHealth {
                provider_instance_id: ProviderInstanceId::from(format!("p{i}")),
                ..provider_routes[1].clone()
            })
            .collect();
    }
    assert!(
        serde_json::to_value(&too_many).is_err(),
        "65 routes must not serialize"
    );
}
