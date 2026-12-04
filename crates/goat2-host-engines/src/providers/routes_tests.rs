use super::*;

const NOW: &str = "2026-12-04T15:00:00Z";
const LATER: &str = "2026-12-04T15:01:00Z";

#[test]
fn a_route_url_becomes_host_and_port_never_more() {
    assert_eq!(
        endpoint("http://127.0.0.1:8317/v1"),
        Ok(("127.0.0.1".into(), 8317))
    );
    assert_eq!(
        endpoint("https://gateway.example/v1"),
        Ok(("gateway.example".into(), 443))
    );
    assert_eq!(
        endpoint("http://localhost/v1"),
        Ok(("localhost".into(), 80))
    );
    assert_eq!(endpoint("http://[::1]:9000"), Ok(("::1".into(), 9000)));
    // Credentials in the URL are never part of what is checked or shown.
    assert_eq!(
        endpoint("https://user:secret@proxy.example:8443/v1"),
        Ok(("proxy.example".into(), 8443))
    );
    assert!(endpoint("unix:///tmp/proxy.sock").is_err());
    assert!(endpoint("not a url").is_err());
}

#[test]
fn a_new_route_is_unknown_until_checked_and_shows_no_credentials() {
    let mut t = RouteTable::default();
    t.set(
        "codex",
        Some("https://user:secret@proxy.example:8443/v1"),
        NOW,
    );
    let h = t.health();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].state, ProviderRouteState::Undetermined);
    assert_eq!(
        h[0].reason.as_deref(),
        Some("not checked yet: proxy.example:8443")
    );
    assert!(!format!("{h:?}").contains("secret"));
    assert_eq!(
        t.targets(),
        vec![("codex".into(), "proxy.example".into(), 8443)]
    );
}

#[test]
fn the_version_moves_only_when_what_is_shown_changes() {
    let mut t = RouteTable::default();
    t.set("codex", Some("http://127.0.0.1:8317/v1"), NOW);
    let v = t.version();
    t.set("codex", Some("http://127.0.0.1:8317/other"), NOW);
    assert_eq!(t.version(), v, "same endpoint, same route");
    let at = ("127.0.0.1".to_owned(), 8317);
    t.record("codex", &at, Err("down".into()), NOW);
    let down = t.version();
    assert!(down > v);
    t.record("codex", &at, Err("down".into()), LATER);
    assert_eq!(t.version(), down, "the same finding again wakes nobody");
    assert_eq!(t.health()[0].checked_at, LATER);
    t.record("codex", &at, Ok(()), LATER);
    assert!(t.version() > down);
    assert_eq!(t.health()[0].state, ProviderRouteState::Ok);
    assert_eq!(t.health()[0].reason, None);
    let up = t.version();
    t.set("codex", None, LATER);
    assert!(t.version() > up);
    assert!(t.health().is_empty());
}

#[test]
fn an_uncheckable_route_stays_unknown_with_its_reason_and_is_not_dialled() {
    let mut t = RouteTable::default();
    t.set("claude", Some("unix:///tmp/proxy.sock"), NOW);
    assert!(t.targets().is_empty());
    let h = t.health();
    assert_eq!(h[0].state, ProviderRouteState::Undetermined);
    assert_eq!(
        h[0].reason.as_deref(),
        Some("the route uses unix, which this host cannot check")
    );
}

#[test]
fn turned_off_and_removed_instances_lose_their_route_and_the_list_is_capped() {
    let mut t = RouteTable::default();
    for i in 0..70 {
        t.set(&format!("p{i:02}"), Some("http://127.0.0.1:1/v1"), NOW);
    }
    assert_eq!(t.health().len(), goat2_contracts::MAX_PROVIDER_ROUTES);
    t.retain(&|id| id == "p01");
    assert_eq!(t.health().len(), 1);
    assert_eq!(t.health()[0].provider_instance_id.as_str(), "p01");
}

#[tokio::test]
async fn a_listening_endpoint_is_reachable_and_a_closed_one_refuses() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let open = listener.local_addr().unwrap().port();
    assert_eq!(check("127.0.0.1", open, ROUTE_CHECK_TIMEOUT).await, Ok(()));
    // A port that was free a moment ago: bound, read, released.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let why = check("127.0.0.1", closed, ROUTE_CHECK_TIMEOUT)
        .await
        .unwrap_err();
    assert_eq!(
        why,
        format!("the model endpoint at 127.0.0.1:{closed} refused the connection")
    );
    drop(listener);
}

/// Review: a check that was in flight when the route changed must not land on the new route.
#[test]
fn a_result_for_an_endpoint_the_route_no_longer_names_is_dropped() {
    let mut t = RouteTable::default();
    t.set("codex", Some("http://127.0.0.1:8317/v1"), NOW);
    let old = ("127.0.0.1".to_owned(), 8317);
    t.set("codex", Some("http://127.0.0.1:9000/v1"), NOW);
    let v = t.version();
    t.record("codex", &old, Ok(()), LATER);
    assert_eq!(t.version(), v);
    assert_eq!(t.health()[0].state, ProviderRouteState::Undetermined);
    assert_eq!(
        t.health()[0].reason.as_deref(),
        Some("not checked yet: 127.0.0.1:9000")
    );
}
