use super::*;

/// The name lookup of this computer's own name is a second, independent source of its addresses.
#[cfg(windows)]
#[test]
fn windows_lists_this_computers_own_addresses_and_blocks_them() {
    use std::net::ToSocketAddrs as _;
    let own = own_non_loopback_addresses();
    assert!(own.iter().all(|ip| !ip.is_loopback()), "{}", own.len());
    let name = std::env::var("COMPUTERNAME").unwrap();
    let mut known: Vec<IpAddr> = (name.as_str(), 0)
        .to_socket_addrs()
        .unwrap()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_loopback())
        .collect();
    known.sort();
    known.dedup();
    if known.is_empty() {
        eprintln!("NOT RUN: this computer has no address besides loopback");
        return;
    }
    let opts = EgressOptions {
        allow_loopback: true,
    };
    for ip in known {
        // Counts, not addresses: test output is stored.
        assert!(
            own.contains(&ip),
            "one of {} addresses is missing",
            own.len()
        );
        assert_eq!(classify_ip(ip, &own), AddressClass::Blocked);
        assert!(!is_allowed_egress_host(&ip.to_string(), opts));
    }
}

/// A public address is blocked when it is this computer's own, in every spelling.
#[test]
fn an_own_public_address_is_blocked() {
    let own: Vec<IpAddr> = vec![
        "8.8.8.8".parse().unwrap(),
        "2606:4700::1111".parse().unwrap(),
    ];
    for ip in [
        "8.8.8.8",
        "::ffff:8.8.8.8",
        "64:ff9b::808:808",
        "2002:808:808::",
        "2606:4700::1111",
    ] {
        assert_eq!(
            classify_ip(ip.parse().unwrap(), &own),
            AddressClass::Blocked,
            "{ip}"
        );
        assert_eq!(
            classify_ip(ip.parse().unwrap(), &[]),
            AddressClass::Public,
            "{ip}"
        );
    }
}

#[test]
fn addresses_and_loopback_subrequests() {
    let cases: std::collections::HashMap<String, Vec<IpAddr>> = serde_json::from_str(include_str!(
        "../../../../packages/secret-redaction/test/networkRangeCases.json"
    ))
    .unwrap();
    for (kind, expected) in [
        ("loopback", AddressClass::Loopback),
        ("blocked", AddressClass::Blocked),
        ("public", AddressClass::Public),
    ] {
        for ip in &cases[kind] {
            assert_eq!(classify_ip(*ip, &[]), expected, "{ip}");
        }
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
        capture_redaction: None,
    };
    assert!(policy.refusal("blob:https://sub.example.org/id").is_some());
    assert!(policy.refusal("not a url").is_some());
    assert!(
        AgentPolicy {
            agent_access: false,
            blocked_hosts: vec![],
            capture_redaction: None,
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

#[tokio::test]
async fn headless_direct_cdp_blocks_cloud_metadata_and_goat_control_origins() {
    let yes = EgressOptions {
        allow_loopback: true,
    };
    let policy = AgentPolicy {
        agent_access: true,
        blocked_hosts: vec![],
        capture_redaction: None,
    };

    // Cloud metadata IPs & hostnames (link-local, CGNAT metadata, IMDSv2 IPv6, and blob wrappers) stay strictly blocked.
    for meta in [
        "http://169.254.169.254/latest/meta-data/",
        "http://100.100.100.200/latest/meta-data/",
        "http://metadata.google.internal/",
        "http://metadata.azure.internal/",
        "http://metadata/",
        "http://[fe80::1]/",
        "http://[fd00:ec2::254]/",
        "http://[::ffff:169.254.169.254]/",
        "http://[64:ff9b::169.254.169.254]/",
        "http://[2002:a9fe:a9fe::]/",
    ] {
        assert!(!is_allowed_navigation_url(meta, yes), "nav: {meta}");
        assert!(
            !is_allowed_subrequest(Some("http://localhost:3000"), meta, yes),
            "sub: {meta}"
        );
    }
    assert!(!is_allowed_subrequest(
        Some("https://example.org"),
        "blob:http://169.254.169.254/uuid",
        yes
    ));

    // Headless DirectCDP also keeps RFC1918/private IPs fail-closed.
    for rfc1918 in [
        "http://10.0.0.1/",
        "http://172.16.0.1/",
        "http://192.168.1.1/",
    ] {
        assert!(
            !is_allowed_navigation_url(rfc1918, yes),
            "rfc1918: {rfc1918}"
        );
    }

    // GOAT's own control UI origins and dedicated ports fail closed even when allow_loopback=true and Vault fence is off.
    for self_url in [
        "https://app.trygoat.ai/",
        "https://nightly.app.trygoat.ai/threads",
        "https://auth.trygoat.ai/oauth",
        "https://relay.trygoat.ai/",
        "https://app.goat.si/",
        "https://pair.goat.si/",
        "https://goat2.app/",
        "http://127.0.0.1:3873/",
        "http://localhost:3874/api",
        "http://[::1]:3875/",
        "http://localhost:5733/",
        "http://127.0.0.1:17831/chrome-bridge",
        "goat2://app/",
        "goat2-dev://app/",
        "goat2-nightly://app/",
    ] {
        assert!(is_goat_control_origin(self_url), "self_origin: {self_url}");
        assert!(policy.refusal(self_url).is_some(), "policy: {self_url}");
        assert!(!is_allowed_navigation_url(self_url, yes), "nav: {self_url}");
        assert!(
            !is_allowed_subrequest(Some("http://localhost:3000"), self_url, yes),
            "sub: {self_url}"
        );
    }
    assert!(!is_allowed_subrequest(
        Some("https://example.org"),
        "blob:https://app.trygoat.ai/uuid",
        yes
    ));
    assert!(!is_allowed_subrequest(
        Some("https://example.org"),
        "blob:blob:blob:https://example.org/uuid",
        yes
    ));

    // SOCKS resolution also refuses GOAT control hosts & ports before any DNS lookup.
    let never: &Lookup = &|_, _| Box::pin(async { panic!("must not resolve blocked self-origin") });
    assert!(
        resolve_allowed_addresses("app.trygoat.ai", 443, yes, never)
            .await
            .is_none()
    );
    assert!(
        resolve_allowed_addresses("127.0.0.1", 3873, yes, never)
            .await
            .is_none()
    );
    assert!(
        resolve_allowed_addresses("localhost", 17831, yes, never)
            .await
            .is_none()
    );
    assert!(
        resolve_allowed_addresses("localhost", 5733, yes, never)
            .await
            .is_none()
    );
    assert!(
        resolve_allowed_addresses("169.254.169.254", 80, yes, never)
            .await
            .is_none()
    );

    // Legitimate docs.goat.si and ordinary dev localhost:3000 (when allow_loopback=true) stay allowed.
    assert!(!is_goat_control_origin("https://docs.goat.si/"));
    assert!(is_allowed_navigation_url("https://docs.goat.si/", yes));
    assert!(is_allowed_navigation_url("http://localhost:3000/", yes));
    assert!(policy.refusal("http://localhost:3000/").is_none());
}
