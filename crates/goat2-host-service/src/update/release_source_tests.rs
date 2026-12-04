use super::*;

#[test]
fn a_build_knows_its_channel_from_its_release_tag() {
    assert_eq!(channel_of("goat2-v0.2.0"), Some(Channel::Stable));
    assert_eq!(channel_of("goat2-v1.10.3"), Some(Channel::Stable));
    assert_eq!(
        channel_of("goat2-v0.1.0-nightly.20261203.1"),
        Some(Channel::Nightly)
    );
    assert_eq!(channel_of("goat2-v0.1.0-nightly.7"), Some(Channel::Nightly));
    for other in [
        "0.0.0",
        "0.0.0+03ad00b6949b",
        "goat2-v0.1",
        "goat2-v01.2.3",
        "goat2-v0.1.0-preview.1",
        "goat2-v0.1.0-nightly.2026120.1",
        "v0.2.0",
    ] {
        assert_eq!(channel_of(other), None, "{other}");
    }
}

/// An explicit source wins, then GOAT2_RELEASE_BASE_URL, then the build's default; a dev build
/// has no default.
#[test]
fn the_release_source_is_explicit_then_env_then_the_build_default() {
    let stable = "goat2-v0.2.0";
    let nightly = "goat2-v0.2.0-nightly.20261204.1";
    assert_eq!(
        release_base(None, None, stable).as_deref(),
        Some(DEFAULT_STABLE_RELEASE_BASE)
    );
    assert_eq!(
        release_base(None, None, nightly).as_deref(),
        Some(DEFAULT_NIGHTLY_HOST_FEED)
    );
    assert_eq!(release_base(None, None, "0.0.0+abc"), None);
    let mirror = "https://mirror.example/goat2/".to_owned();
    assert_eq!(
        release_base(None, Some(mirror.clone()), nightly),
        Some(mirror.clone())
    );
    assert_eq!(
        release_base(None, Some(mirror.clone()), "0.0.0+abc"),
        Some(mirror.clone())
    );
    assert_eq!(
        release_base(None, Some("  ".into()), stable).as_deref(),
        Some(DEFAULT_STABLE_RELEASE_BASE)
    );
    assert_eq!(
        release_base(Some("https://cli.example/"), Some(mirror), stable).as_deref(),
        Some("https://cli.example/")
    );
    for default in [DEFAULT_STABLE_RELEASE_BASE, DEFAULT_NIGHTLY_HOST_FEED] {
        assert!(
            crate::update::validate_release_base_url(default).is_ok(),
            "{default}"
        );
    }
    assert!(is_host_feed(
        &Url::parse(DEFAULT_NIGHTLY_HOST_FEED).unwrap()
    ));
    assert!(!is_host_feed(
        &Url::parse(DEFAULT_STABLE_RELEASE_BASE).unwrap()
    ));
}

/// A feed as verify-release-artifacts.ts writes it.
fn feed(tag: &str, archives: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 1,
        "tag": tag,
        "version": tag.trim_start_matches("goat2-v"),
        "channel": "nightly",
        "commit": "0".repeat(40),
        "shortSha": "0".repeat(12),
        "sha256sumsUrl": format!("https://github.com/goat-si/goat2-releases/releases/download/{tag}/SHA256SUMS"),
        "archives": archives,
    }))
    .unwrap()
}

#[test]
fn a_host_feed_names_the_tag_sums_and_this_platforms_archive() {
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let url = format!(
        "https://github.com/goat-si/goat2-releases/releases/download/{tag}/goat2-host-linux-x64.tar.gz"
    );
    let body = feed(
        tag,
        serde_json::json!({
            "linux-x64": {"fileName": "goat2-host-linux-x64.tar.gz", "url": url, "sha256": "0".repeat(64), "size": 1},
        }),
    );
    let release = parse_host_feed(
        &body,
        &remote_origin(),
        Some(("linux-x64", "goat2-host-linux-x64.tar.gz")),
    )
    .unwrap();
    assert_eq!(release.tag, tag);
    assert!(
        release
            .sums_url
            .as_str()
            .ends_with(&format!("/{tag}/SHA256SUMS"))
    );
    assert_eq!(
        release.archive,
        Some((
            "goat2-host-linux-x64.tar.gz".to_owned(),
            Url::parse(&url).unwrap()
        ))
    );
    assert_eq!(
        parse_host_feed(&body, &remote_origin(), None)
            .unwrap()
            .archive,
        None
    );

    let missing = parse_host_feed(
        &body,
        &remote_origin(),
        Some(("linux-arm64", "goat2-host-linux-arm64.tar.gz")),
    );
    assert!(missing.unwrap_err().contains("linux-arm64"));
    let renamed = parse_host_feed(
        &body,
        &remote_origin(),
        Some(("linux-x64", "goat2-host-linux-x64.zip")),
    );
    assert!(renamed.is_err());
}

#[test]
fn a_bad_host_feed_is_refused() {
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    let plain_http = serde_json::json!({
        "linux-x64": {"fileName": "goat2-host-linux-x64.tar.gz", "url": "http://evil.example/a.tar.gz"},
    });
    assert!(
        parse_host_feed(
            &feed(tag, plain_http),
            &remote_origin(),
            Some(("linux-x64", "goat2-host-linux-x64.tar.gz"))
        )
        .is_err()
    );
    assert!(parse_host_feed(&feed("../x", serde_json::json!({})), &remote_origin(), None).is_err());
    assert!(parse_host_feed(b"not json", &remote_origin(), None).is_err());
    let mut wrong_schema: serde_json::Value =
        serde_json::from_slice(&feed(tag, serde_json::json!({}))).unwrap();
    wrong_schema["schemaVersion"] = 2.into();
    assert!(
        parse_host_feed(
            &serde_json::to_vec(&wrong_schema).unwrap(),
            &remote_origin(),
            None
        )
        .is_err()
    );
    let huge = vec![b' '; MAX_HOST_FEED_BYTES as usize + 1];
    assert!(parse_host_feed(&huge, &remote_origin(), None).is_err());
}

#[test]
fn version_documents_are_read_like_the_fleet_updater_reads_them() {
    use VersionDocument::*;
    let base = Url::parse("https://mirror.example/goat2").unwrap();
    let sources: Vec<(String, VersionDocument)> = version_sources(&base)
        .into_iter()
        .map(|(url, doc)| (url.to_string(), doc))
        .collect();
    assert_eq!(
        sources,
        [
            (
                "https://mirror.example/goat2/latest".to_owned(),
                Named("latest")
            ),
            (
                "https://mirror.example/goat2/manifest.json".to_owned(),
                Named("manifest.json")
            ),
            (
                "https://mirror.example/goat2/latest.json".to_owned(),
                Named("latest.json")
            ),
        ]
    );
    let feed_url = Url::parse(DEFAULT_NIGHTLY_HOST_FEED).unwrap();
    assert_eq!(version_sources(&feed_url), [(feed_url, HostFeed)]);

    assert_eq!(
        version_from(Named("latest"), b"goat2-v0.2.0\n").as_deref(),
        Some("goat2-v0.2.0")
    );
    assert_eq!(version_from(Named("latest"), b"../etc\n"), None);
    assert_eq!(
        version_from(Named("manifest.json"), br#"{"version":"3.1.0"}"#).as_deref(),
        Some("3.1.0")
    );
    assert_eq!(
        version_from(
            Named("latest.json"),
            br#"{"version":"1","latestVersion":"3.2.0"}"#
        )
        .as_deref(),
        Some("3.2.0")
    );
    assert_eq!(version_from(Named("latest.json"), b"{}"), None);
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    assert_eq!(
        version_from(HostFeed, &feed(tag, serde_json::json!({}))).as_deref(),
        Some(tag)
    );
}

/// A release redirect may go to an https URL with a query string (GitHub's signed asset URLs) or
/// stay on loopback http; never to remote http, another scheme, or a URL with credentials.
#[test]
fn release_redirects_allow_signed_https_urls_only() {
    let remote = remote_origin();
    let local = Url::parse("http://127.0.0.1:8080/releases/latest/download/").unwrap();
    let target = |raw: &str| Url::parse(raw).unwrap();
    for ok in [
        "https://objects.githubusercontent.com/github-production-release-asset/1?X-Amz-Signature=abc&response-content-disposition=attachment",
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v0.3.0/latest",
    ] {
        assert!(target_allowed(&remote, &target(ok)), "{ok}");
        assert!(target_allowed(&local, &target(ok)), "{ok}");
    }
    // A remote source never leads to this machine (any scheme) or to plain http.
    for bad in [
        "http://evil.example/latest",
        "http://127.0.0.1:8080/releases/download/x/latest?sig=1",
        "https://127.0.0.1/latest",
        "https://localhost./latest",
        "https://api.localhost/latest",
        "https://[::1]/latest",
        "https://[::ffff:127.0.0.1]/latest",
        "https://0.0.0.0/latest",
        "ftp://example.com/latest",
        "https://user:pass@example.com/latest",
        "file:///etc/passwd",
    ] {
        assert!(!target_allowed(&remote, &target(bad)), "{bad}");
    }
    // A mirror on this machine may lead to itself.
    assert!(target_allowed(
        &local,
        &target("http://127.0.0.1:8080/releases/download/x/latest?sig=1")
    ));
    assert!(!target_allowed(
        &local,
        &target("http://evil.example/latest")
    ));
}

fn remote_origin() -> Url {
    Url::parse(DEFAULT_NIGHTLY_HOST_FEED).unwrap()
}

/// A remote feed may not send the host to a service on its own loopback (or to plain http).
#[test]
fn a_remote_feed_may_not_lead_to_loopback() {
    let tag = "goat2-v0.2.0-nightly.20261204.1";
    for target in [
        "https://127.0.0.1:8443/goat2-host-linux-x64.tar.gz",
        "https://localhost/goat2-host-linux-x64.tar.gz",
        "https://[::1]/goat2-host-linux-x64.tar.gz",
        "http://127.0.0.1:8080/goat2-host-linux-x64.tar.gz",
    ] {
        let body = feed(
            tag,
            serde_json::json!({
                "linux-x64": {"fileName": "goat2-host-linux-x64.tar.gz", "url": target},
            }),
        );
        assert!(
            parse_host_feed(
                &body,
                &remote_origin(),
                Some(("linux-x64", "goat2-host-linux-x64.tar.gz"))
            )
            .is_err(),
            "{target}"
        );
    }
}

/// A `latest` that names an older release than the running build is refused (an unsigned feed or
/// pointer could replay an older signed release); newer, equal and non-release versions pass.
#[test]
fn an_older_latest_release_is_refused() {
    let now = "goat2-v0.2.0-nightly.20261204.2";
    for older in [
        "goat2-v0.2.0-nightly.20261204.1",
        "goat2-v0.2.0-nightly.20261203.9",
        "goat2-v0.1.9",
        "goat2-v0.1.0-nightly.20261231.1",
    ] {
        let err = refuse_rollback(older, now).unwrap_err();
        assert!(err.contains(older) && err.contains("--version"), "{err}");
    }
    for fine in [
        now,
        "goat2-v0.2.0-nightly.20261204.3",
        "goat2-v0.2.0",
        "goat2-v0.3.0-nightly.1",
        "0.0.0+abc",
    ] {
        assert!(refuse_rollback(fine, now).is_ok(), "{fine}");
    }
    assert!(refuse_rollback("goat2-v0.1.0", "0.0.0+dev").is_ok());
    assert!(refuse_rollback("goat2-v0.1.0-nightly.20261204.1", "goat2-v0.1.0").is_err());
}
