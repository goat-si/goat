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
    grants.grant("http://localhost:3000/app");
    assert!(grants.any());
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
    grants.grant("http://127.0.0.1:8080/");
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
    grants.grant("https://example.com/");
    assert!(!grants.any());
    grants.grant("http://LOCALHOST/");
    assert!(grants.allows("http://localhost:80/x"));
    assert!(!grants.allows("https://localhost/"));
}
