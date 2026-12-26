use super::*;

fn opts() -> EgressOptions {
    EgressOptions {
        allow_loopback: true,
    }
}

fn open_policy() -> AgentPolicy {
    AgentPolicy {
        agent_access: true,
        blocked_hosts: Vec::new(),
        capture_redaction: None,
    }
}

fn doc(url: &str) -> PausedRequest<'_> {
    PausedRequest {
        url,
        is_document: true,
        is_main_frame: true,
        frame_url: None,
        parent_frame_url: None,
        previous_hop: None,
    }
}

fn sub<'a>(url: &'a str, frame_url: &'a str) -> PausedRequest<'a> {
    PausedRequest {
        url,
        is_document: false,
        is_main_frame: false,
        frame_url: Some(frame_url),
        parent_frame_url: None,
        previous_hop: None,
    }
}

/// A navigation to url that landed.
fn open(grants: &LoopbackGrants, url: &str) {
    if let Some(grant) = grants.begin(url) {
        grant.commit();
    }
}

#[test]
fn public_navigation_passes_and_private_or_metadata_never_does() {
    let grants = LoopbackGrants::default();
    assert!(allow_paused(
        &doc("https://example.com/"),
        &open_policy(),
        opts(),
        &grants
    ));
    for url in [
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.1/",
        "http://metadata.google.internal/",
        "file:///etc/passwd",
        "chrome://settings",
    ] {
        assert!(
            !allow_paused(&doc(url), &open_policy(), opts(), &grants),
            "{url}"
        );
    }
}

#[test]
fn loopback_navigation_needs_an_agent_grant() {
    let grants = LoopbackGrants::default();
    assert!(!allow_paused(
        &doc("http://127.0.0.1:3000/"),
        &open_policy(),
        opts(),
        &grants
    ));
    open(&grants, "http://localhost:3000/app");
    assert!(grants.allows_endpoint("localhost", 3000));
    assert!(allow_paused(
        &doc("http://localhost:3000/other"),
        &open_policy(),
        opts(),
        &grants
    ));
    assert!(!allow_paused(
        &doc("http://localhost:4000/"),
        &open_policy(),
        opts(),
        &grants
    ));
    // A loopback page may move itself to another loopback port (its own initiator rule).
    let mut from_loopback = doc("http://localhost:4000/");
    from_loopback.frame_url = Some("http://localhost:3000/app");
    assert!(allow_paused(
        &from_loopback,
        &open_policy(),
        opts(),
        &grants
    ));
    // Loopback stays off entirely when the backend does not allow it.
    let no_loopback = EgressOptions {
        allow_loopback: false,
    };
    assert!(!allow_paused(
        &doc("http://localhost:3000/"),
        &open_policy(),
        no_loopback,
        &grants
    ));
}

#[test]
fn public_pages_cannot_reach_loopback_by_subrequest_or_redirect() {
    let grants = LoopbackGrants::default();
    open(&grants, "http://127.0.0.1:8080/");
    assert!(!allow_paused(
        &sub("http://127.0.0.1:8080/admin", "https://evil.example/"),
        &open_policy(),
        opts(),
        &grants
    ));
    assert!(allow_paused(
        &sub("http://127.0.0.1:8080/api", "http://127.0.0.1:8080/"),
        &open_policy(),
        opts(),
        &grants
    ));
    // A public hop redirecting to loopback is refused even for a granted main-frame target.
    let mut hop = doc("http://127.0.0.1:8080/");
    hop.previous_hop = Some("https://evil.example/redirect");
    assert!(!allow_paused(&hop, &open_policy(), opts(), &grants));
    // A child frame document is judged by its parent frame.
    let frame = PausedRequest {
        url: "http://127.0.0.1:8080/",
        is_document: true,
        is_main_frame: false,
        frame_url: None,
        parent_frame_url: Some("https://evil.example/"),
        previous_hop: None,
    };
    assert!(!allow_paused(&frame, &open_policy(), opts(), &grants));
}

#[test]
fn the_agent_policy_blocks_hosts_subdomains_and_everything_when_off() {
    let grants = LoopbackGrants::default();
    let blocked = AgentPolicy {
        agent_access: true,
        blocked_hosts: vec!["bank.example".to_owned()],
        capture_redaction: None,
    };
    assert!(!allow_paused(
        &doc("https://bank.example/"),
        &blocked,
        opts(),
        &grants
    ));
    assert!(!allow_paused(
        &sub("https://cdn.bank.example/x.js", "https://ok.example/"),
        &blocked,
        opts(),
        &grants
    ));
    assert!(allow_paused(
        &doc("https://ok.example/"),
        &blocked,
        opts(),
        &grants
    ));
    let off = AgentPolicy {
        agent_access: false,
        blocked_hosts: Vec::new(),
        capture_redaction: None,
    };
    assert!(!allow_paused(
        &doc("https://ok.example/"),
        &off,
        opts(),
        &grants
    ));
}

#[test]
fn grants_ignore_non_loopback_urls_and_normalize_ports() {
    let grants = LoopbackGrants::default();
    open(&grants, "https://example.com/");
    assert!(!grants.allows_endpoint("example.com", 443));
    open(&grants, "http://LOCALHOST/");
    assert!(grants.allows("http://localhost:80/x"));
    assert!(!grants.allows("https://localhost/"));
}

#[test]
fn a_navigation_grant_ends_with_a_failure_unless_another_one_holds_it() {
    let grants = LoopbackGrants::default();
    let url = "http://localhost:3000/";
    let first = grants.begin(url).unwrap();
    let second = grants.begin("http://localhost:3000/other").unwrap();
    drop(first);
    assert!(grants.allows(url), "the second navigation still runs");
    drop(second);
    assert!(!grants.allows(url));
    assert!(!grants.allows_endpoint("localhost", 3000));
    // One that landed outlives a later failure on the same origin.
    open(&grants, url);
    drop(grants.begin(url));
    assert!(grants.allows(url));
}

#[test]
fn the_proxy_is_asked_for_one_host_and_port() {
    let grants = LoopbackGrants::default();
    open(&grants, "http://localhost:3000/");
    open(&grants, "http://[::1]:4000/");
    let authorize = grants.proxy_authorizer();
    assert!(authorize("localhost", 3000) && authorize("LOCALHOST.", 3000));
    assert!(authorize("::1", 4000) && authorize("0:0:0:0:0:0:0:1", 4000));
    for (host, port) in [
        ("localhost", 3001),
        ("127.0.0.1", 3000),
        ("app.localhost", 3000),
        ("::1", 3000),
    ] {
        assert!(!authorize(host, port), "{host}:{port}");
    }
}

/// A local app calling its API on another port reaches that port and no other; a public page's refused
/// request opens nothing.
#[test]
fn approved_loopback_requests_open_their_own_endpoint() {
    let grants = LoopbackGrants::default();
    open(&grants, "http://localhost:3000/");
    assert!(!allow_paused(
        &sub("http://localhost:8080/api", "https://evil.example/"),
        &open_policy(),
        opts(),
        &grants
    ));
    assert!(!grants.allows_endpoint("localhost", 8080));
    assert!(allow_paused(
        &sub("http://localhost:8080/api", "http://localhost:3000/"),
        &open_policy(),
        opts(),
        &grants
    ));
    assert!(grants.allows_endpoint("localhost", 8080));
    assert!(!grants.allows_endpoint("localhost", 8081));
    // It lets a connection through, not a navigation.
    assert!(!grants.allows("http://localhost:8080/"));
}

/// The Fetch domain never pauses a WebSocket, so the event that announces it opens its endpoint.
#[test]
fn a_socket_of_a_loopback_page_opens_its_own_endpoint() {
    let grants = LoopbackGrants::default();
    let blocked = AgentPolicy {
        blocked_hosts: vec!["localhost".to_owned()],
        ..open_policy()
    };
    let socket = "ws://localhost:8080/feed";
    for (page, policy) in [
        ("https://evil.example/", open_policy()),
        ("about:blank", open_policy()),
        ("http://localhost:3000/", blocked),
    ] {
        note_socket(page, socket, &policy, opts(), &grants);
        assert!(!grants.allows_endpoint("localhost", 8080), "{page}");
    }
    note_socket(
        "http://localhost:3000/",
        socket,
        &open_policy(),
        opts(),
        &grants,
    );
    assert!(grants.allows_endpoint("localhost", 8080));
    assert!(!grants.allows_endpoint("localhost", 8081));
    assert!(!grants.allows("http://localhost:8080/"));
}
