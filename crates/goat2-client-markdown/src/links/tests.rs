use super::*;

fn file(path: &str, line: Option<u32>, column: Option<u32>, end_line: Option<u32>) -> LinkTarget {
    LinkTarget::File {
        path: path.to_string(),
        line,
        column,
        end_line,
        network: path.starts_with("\\\\"),
    }
}

const DANGEROUS: LinkTarget = LinkTarget::Blocked {
    reason: BlockedReason::DangerousScheme,
};
const UNSUPPORTED: LinkTarget = LinkTarget::Blocked {
    reason: BlockedReason::UnsupportedScheme,
};

#[test]
fn blocks_script_and_data_urls_even_obfuscated() {
    for href in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "java\tscript:alert(1)",
        "java\nscript:alert(1)",
        " \u{1}javascript:alert(1)",
        "vbscript:msgbox",
        "data:text/html,<script>alert(1)</script>",
        "DATA:image/png;base64,AAAA",
    ] {
        assert_eq!(classify_link(href), DANGEROUS, "{href:?}");
    }
    for href in [
        "ftp://x",
        "tel:123",
        "intent://x",
        "//evil.example/x",
        "c:alert",
    ] {
        assert_eq!(classify_link(href), UNSUPPORTED, "{href:?}");
    }
    assert_eq!(
        classify_link("  "),
        LinkTarget::Blocked {
            reason: BlockedReason::Empty
        }
    );
}

#[test]
fn thread_citation_context() {
    assert_eq!(
        classify_link("goat-thread://v1/thr%5Fa"),
        LinkTarget::Thread {
            thread_id: "thr%5Fa".into()
        }
    );
    for bad in [
        "goat-thread://v1/..",
        "goat-thread://v1/%2e%2e",
        "goat-thread://v1/a/b",
        "goat-thread://v1/a?b",
        "goat-thread://v1/a#b",
        "goat-thread://v1/",
    ] {
        assert_eq!(classify_link(bad), UNSUPPORTED, "{bad:?}");
    }
    assert_eq!(
        classify_link("goat-citation://v1/c1"),
        LinkTarget::Citation {
            href: "goat-citation://v1/c1".into()
        }
    );
    assert_eq!(
        classify_link("t3-context://v1/file/x"),
        LinkTarget::Context {
            href: "t3-context://v1/file/x".into()
        }
    );
    assert_eq!(
        classify_link("main.rs:12"),
        file("main.rs", Some(12), None, None)
    );
}

#[test]
fn a_mentioned_thread_opens_that_thread() {
    let thread = |id: &str| LinkTarget::Thread {
        thread_id: id.into(),
    };
    // As composer mentions are sent: the id, and the machine before it when it is another one.
    for (href, id) in [
        ("thread:thr_a", "thr_a"),
        ("THREAD:thr_a", "thr_a"),
        ("thread:thr_%28c%29", "thr_(c)"),
        ("thread:thr%255Fa", "thr%5Fa"),
        ("thread:mac-studio:thr_a", "goat2-remote:mac-studio:thr_a"),
        ("thread:node%3A1:thr_a", "goat2-remote:node%3A1:thr_a"),
    ] {
        assert_eq!(classify_link(href), thread(id), "{href:?}");
    }
    for bad in [
        "thread:",
        "thread::thr_a",
        "thread:node:",
        "thread:a:b:c",
        "thread:..",
        "thread:%2e%2e",
        "thread:node:%2e%2e",
        "thread:a/b",
        "thread:a%2Fb",
        "thread:a%252Fb",
        "thread:a%5Cb",
        "thread:a b",
        "thread:a%0Ab",
        "thread:a?b",
        "thread:a#b",
        "thread://thr_a",
        "thread:goat-thread://v1/thr_a",
        "thread:javascript:alert(1)//",
    ] {
        assert_eq!(classify_link(bad), UNSUPPORTED, "{bad:?}");
    }
}

#[test]
fn app_links_open_places_in_the_app() {
    for path in [
        "threads",
        "threads/env-1/thr-9",
        "threads/env%201/thr-9?message=m1#x",
        "threads/env-1/thr-9/pull-requests",
        "thread/env-1/thr-9",
        "bot",
        "bots/env-1/bot-1",
        "inbox?filter=approvals",
        "library",
        "decisions",
        "decisions/env-1/req-1",
        "approvals",
        "handoff",
        "handoffs/env-1/ho-1?threadId=thr-5",
        "artifact/env-1/a1",
        "artifacts/env-1/a1",
        "notes/env-1/folder%2Fnote.md",
        "media/env-1",
        "projects/env-1/p1/files",
        "pr/env-1/7",
        "prs/env-1/owner/name/7",
        "pull-requests/env-1/p1/owner%2Fname/7",
        "settings",
        "settings/usage?tab=limits",
        "settings/account",
        "new?prompt=hello",
        "new/draft",
    ] {
        for scheme in ["goat2", "goat", "GOAT2"] {
            let href = format!("{scheme}://{path}");
            let expected = LinkTarget::Context { href: href.clone() };
            assert_eq!(classify_link(&href), expected, "{href:?}");
        }
    }
}

#[test]
fn app_links_never_pair_approve_or_sign_in() {
    for path in [
        "",
        "/",
        "pair",
        "pair?pen=abc&relay=wss%3A%2F%2Fevil.example",
        "PAIR?pen=abc",
        "p%61ir?pen=abc",
        "/pair?pen=abc",
        "connect/join?token=t",
        "connect-onboarding",
        "connections",
        "connections/new?pen=abc",
        "settings/environment-new?pen=abc",
        "settings//environment-new",
        "settings/environment%2Dnew",
        "Settings/Environment-New",
        "settings/account/delete",
        // The iOS app decodes a path before it trims the slashes.
        "settings/account/delete%2F",
        "settings/account%2Fdelete",
        "settings/%2Faccount/delete",
        "settings/account/delete%252F",
        "settings/environment-new%2F?pen=abc",
        "settings/environment-new%20?pen=abc",
        "settings/environment-new/x",
        "threads/env-1/thr-1/git-confirm?confirmAction=push",
        "threads/env-1/thr-1/Git%2DConfirm%2F?confirmAction=push",
        "threads/env-1/x%ZZ/git%2Dconfirm?confirmAction=push",
        "threads/env-1/x%25/git%252Dconfirm?confirmAction=push",
        "threads/env-1/x%ZZ",
        "settings/auth",
        "settings/waitlist",
        "approve/req-1",
        "mesh-join/token-1",
        "web-login/sess-1",
        "oauth/callback?state=1",
        "oauth/connector-callback",
        "share-handoff?id=1",
        "expo-development-client?url=http://evil.example",
        "issues",
        "unknown/route",
        // Not the route it looks like.
        "threads@evil.example/env-1/thr-1",
        "user:pw@threads/env-1/thr-1",
        "threads:8443/env-1/thr-1",
        "threads.evil.example/x",
        "threads/../pair?pen=abc",
        "threads/%2e%2e/pair",
        "threads/%252e%252e/pair",
        "threads/..%2fpair",
        "threads/env-1/a%5Cb",
        "threads\\..\\pair",
    ] {
        for scheme in ["goat2", "goat"] {
            let href = format!("{scheme}://{path}");
            assert_eq!(classify_link(&href), UNSUPPORTED, "{href:?}");
        }
    }
    for href in [
        "goat2:threads/env-1/thr-1",
        "goat2:/threads/env-1/thr-1",
        "goat2-approve://threads/env-1/thr-1",
        "goat3://threads/env-1/thr-1",
    ] {
        assert_eq!(classify_link(href), UNSUPPORTED, "{href:?}");
    }
    for href in ["goat2\t:javascript:alert(1)", "java\tscript://threads/a/b"] {
        assert!(
            matches!(classify_link(href), LinkTarget::Blocked { .. }),
            "{href:?}"
        );
    }
}

#[test]
fn web_email_thread_anchor() {
    assert_eq!(
        classify_link("https://a.b/c?d#e"),
        LinkTarget::Web {
            url: "https://a.b/c?d#e".into()
        }
    );
    assert_eq!(
        classify_link("mailto:me%40x.io?subject=hi"),
        LinkTarget::Email {
            address: "me@x.io".into()
        }
    );
    assert_eq!(
        classify_link("goat-thread://v1/thr_abc123"),
        LinkTarget::Thread {
            thread_id: "thr_abc123".into()
        }
    );
    assert_eq!(
        classify_link("t3-thread://v1/t-9"),
        LinkTarget::Thread {
            thread_id: "t-9".into()
        }
    );
    assert_eq!(classify_link("goat-thread://v2/x"), UNSUPPORTED);
    assert_eq!(
        classify_link("#install"),
        LinkTarget::Anchor {
            fragment: "install".into()
        }
    );
}

#[test]
fn file_links_with_positions() {
    assert_eq!(
        classify_link("src/main.rs:42"),
        file("src/main.rs", Some(42), None, None)
    );
    assert_eq!(
        classify_link("src/main.rs:42:7"),
        file("src/main.rs", Some(42), Some(7), None)
    );
    assert_eq!(
        classify_link("src/main.rs:42-64"),
        file("src/main.rs", Some(42), None, Some(64))
    );
    assert_eq!(
        classify_link("src/main.rs#L10-L20"),
        file("src/main.rs", Some(10), None, Some(20))
    );
    assert_eq!(
        classify_link("src/main.rs#L10C5"),
        file("src/main.rs", Some(10), Some(5), None)
    );
    assert_eq!(
        classify_link("README.md"),
        file("README.md", None, None, None)
    );
    assert_eq!(
        classify_link("Makefile"),
        file("Makefile", None, None, None)
    );
    assert_eq!(
        classify_link("docs/My%20Folder/"),
        file("docs/My Folder/", None, None, None)
    );
    assert_eq!(
        classify_link("/Users/me/a.ts:3"),
        file("/Users/me/a.ts", Some(3), None, None)
    );
    assert_eq!(classify_link("./x"), file("./x", None, None, None));
    assert_eq!(
        classify_link("C:\\work\\a.rs:9"),
        file("C:\\work\\a.rs", Some(9), None, None)
    );
    assert_eq!(
        classify_link("C:%5Cwork%5Ca%26b.rs#L9"),
        file(r"C:\work\a&b.rs", Some(9), None, None)
    );
    assert_eq!(
        classify_link("c:%2Fa.rs"),
        file("c:/a.rs", None, None, None)
    );
    assert_eq!(classify_link("c:%41"), UNSUPPORTED);
    assert_eq!(
        classify_link("線性代數/考試.pdf"),
        file("線性代數/考試.pdf", None, None, None)
    );
    assert_eq!(
        classify_link("file:///Users/me/My%20File.md#L3"),
        file("/Users/me/My File.md", Some(3), None, None)
    );
    assert_eq!(
        classify_link("file:///C:/x/y.rs"),
        file("C:/x/y.rs", None, None, None)
    );
    assert_eq!(
        classify_link("file://server/share/a.txt"),
        file("\\\\server\\share\\a.txt", None, None, None)
    );
}

#[test]
fn mixed_separator_unc_paths_are_network() {
    for href in [
        "/\\server\\share\\a.txt",
        "/%5Cserver%5Cshare%5Ca.txt",
        "file:/\\server/share/a.txt",
    ] {
        assert!(
            matches!(classify_link(href), LinkTarget::File { network: true, .. }),
            "{href:?} -> {:?}",
            classify_link(href)
        );
    }
    assert!(matches!(
        classify_link("/Users/me/a.txt"),
        LinkTarget::File { network: false, .. }
    ));
}

#[test]
fn non_files_stay_relative() {
    // Like markdownLinks.ts: a slash-separated relative name is a workspace path.
    assert_eq!(
        classify_link("api/users"),
        file("api/users", None, None, None)
    );
    for href in ["?q=1", "/api/users", "tmp/.../a.rs", "me@example.com"] {
        assert!(
            matches!(classify_link(href), LinkTarget::Relative { .. }),
            "{href:?} -> {:?}",
            classify_link(href)
        );
    }
}

/// The same vectors as the web parser (packages/shared/src/artifactLinks.test.ts).
#[test]
fn artifact_links_follow_the_shared_vectors() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../packages/shared/src/artifactLinks.vectors.json"
    ))
    .unwrap();
    for link in vectors["links"].as_array().unwrap() {
        let href = link["href"].as_str().unwrap();
        assert_eq!(
            classify_link(href),
            LinkTarget::Context { href: href.into() },
            "{href}"
        );
    }
    for href in vectors["refused"].as_array().unwrap() {
        let href = href.as_str().unwrap();
        assert!(
            matches!(classify_link(href), LinkTarget::Blocked { .. }),
            "{href}"
        );
    }
}
