use super::*;

#[test]
fn addresses_and_loopback_subrequests() {
    for (ip, expected) in [
        ("169.254.169.254", AddressClass::Blocked),
        ("fd00:ec2::254", AddressClass::Blocked),
        ("100.100.100.200", AddressClass::Blocked),
        ("::ffff:10.0.0.1", AddressClass::Blocked),
        ("64:ff9b::7f00:1", AddressClass::Blocked),
        ("2002:7f00:1::", AddressClass::Blocked),
        ("8.8.8.8", AddressClass::Public),
        ("2606:4700::1111", AddressClass::Public),
    ] {
        assert_eq!(classify_ip(ip.parse().unwrap(), &[]), expected, "{ip}");
    }
    let opts = EgressOptions {
        allow_loopback: true,
    };
    assert!(!is_allowed_subrequest(
        Some("https://example.com"),
        "http://127.0.0.1",
        opts
    ));
    assert!(is_allowed_subrequest(
        Some("http://localhost"),
        "http://127.0.0.1",
        opts
    ));
}

#[tokio::test]
async fn dns_rebinding_and_policy_are_refused() {
    let opts = EgressOptions {
        allow_loopback: true,
    };
    let lookup: &Lookup = &|_, p| {
        Box::pin(async move {
            Ok(vec![
                SocketAddr::new("8.8.8.8".parse().unwrap(), p),
                SocketAddr::new("127.0.0.1".parse().unwrap(), p),
            ])
        })
    };
    assert!(
        resolve_allowed_addresses("example.org", 80, opts, lookup)
            .await
            .is_none()
    );
    let policy = AgentPolicy {
        agent_access: true,
        blocked_hosts: vec!["example.org".into()],
    };
    assert!(policy.refusal("blob:https://sub.example.org/id").is_some());
    assert!(policy.refusal("not a url").is_some());
    assert!(
        AgentPolicy {
            agent_access: false,
            blocked_hosts: vec![]
        }
        .refusal("about:blank")
        .is_some()
    );
    assert!(!is_allowed_navigation_url("http://169.254.169.254", opts));
    assert!(!is_allowed_navigation_url("data:text/plain,ok", opts));
    assert!(!is_allowed_navigation_url("DATA:text/html,<p>x</p>", opts));
}

#[test]
fn navigation_and_subrequest_matrix() {
    let yes = EgressOptions {
        allow_loopback: true,
    };
    let no = EgressOptions {
        allow_loopback: false,
    };
    for bad in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "http://metadata.google.internal/",
        "http://0x7f000001/\n",
    ] {
        assert!(!is_allowed_navigation_url(bad, yes));
    }
    assert!(is_allowed_navigation_url("about:blank", yes));
    assert!(is_allowed_navigation_url("http://0x7f000001/", yes));
    assert!(!is_allowed_navigation_url("http://0x7f000001/", no));
    for initiator in [
        None,
        Some("about:blank"),
        Some("data:text/html,hi"),
        Some("https://public.example"),
    ] {
        assert!(!is_allowed_subrequest(initiator, "ws://localhost:80", yes));
    }
    assert!(is_allowed_subrequest(
        Some("http://foo.localhost"),
        "wss://127.0.0.1",
        yes
    ));
    assert!(!is_allowed_subrequest(
        Some("http://foo.localhost"),
        "wss://127.0.0.1",
        no
    ));
    assert!(is_allowed_subrequest(None, "https://example.org", yes));
}

#[tokio::test]
async fn literal_and_loopback_resolution() {
    let yes = EgressOptions {
        allow_loopback: true,
    };
    let loopback: &Lookup =
        &|_, p| Box::pin(async move { Ok(vec![SocketAddr::new("127.0.0.1".parse().unwrap(), p)]) });
    assert!(
        resolve_allowed_addresses("example.org", 80, yes, loopback)
            .await
            .is_none()
    );
    assert!(
        resolve_allowed_addresses("localhost", 80, yes, loopback)
            .await
            .is_some()
    );
    assert!(
        resolve_allowed_addresses(
            "localhost",
            80,
            EgressOptions {
                allow_loopback: false
            },
            loopback
        )
        .await
        .is_none()
    );
    let never: &Lookup = &|_, _| Box::pin(async { panic!("literal must not resolve") });
    assert!(
        resolve_allowed_addresses("8.8.8.8", 443, yes, never)
            .await
            .is_some()
    );
}
