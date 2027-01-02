use super::*;

#[test]
fn coding_credentials_are_blocked_for_every_purpose() {
    let paths = [
        "/Users/u/.codex/auth.json",
        "/Users/u/.codex-2/auth.json",
        "/Users/u/.codex_work/auth.json",
        "/tmp/.CODEX/AUTH.JSON.",
        "/tmp/.codex/auth.json::$DATA",
        "/tmp/.claude/.credentials.json",
        "/Users/u/.claude-work/.credentials.json",
        "/tmp/.gemini/oauth_creds.json",
        "/Users/u/.gemini2/oauth_creds.json",
        "/tmp/.gemini/antigravity/antigravity-oauth-token",
        "/tmp/.gemini/antigravity-extra/jetski-standalone-oauth-token",
        "/Users/u/.omo/agent/auth.json",
        "/Users/u/.omo-2/agent/auth.json",
        "/tmp/.local/share/opencode/auth.json",
        "/Users/u/.local/share/opencode-work/auth.json",
        "/Users/u/.config/gh/hosts.yml",
        "/Users/u/.config/gh-2/hosts.yml",
        "/Users/u/.config/github-copilot/hosts.json",
        "/Users/u/.config/github-copilot_work/apps.json",
        "/Users/u/.cursor/rules/a.mdc",
        "/Users/u/.cursor-2/mcp.json",
        "/home/u/.grok/config",
        "/home/u/.grok-work/token",
        "/home/u/.pi/auth.json",
        "/home/u/.pi2/session",
        "/Users/u/.hermes/credentials",
        "/Users/u/.hermes_alt/token",
        "/Users/u/.devin/config.json",
        "/Users/u/.devin-2/auth",
        "/Users/u/.kimi/auth.json",
        "/Users/u/.kimi.work/token",
        "/root/.cursor/config",
    ];
    let purposes = [
        AccessPurpose::WorkspaceDocumentRead,
        AccessPurpose::ExternalDocumentRead,
        AccessPurpose::MediaAsset,
        AccessPurpose::WorkspaceConfined,
    ];
    let mut failures = Vec::new();
    for path in paths {
        for purpose in purposes {
            if !is_sensitive_path(Path::new(path), purpose) {
                failures.push(format!("{path}: {purpose:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "unblocked credentials: {failures:?}");
    for path in [
        "/repo/.cursor/rules/x.mdc",
        "/repo/.grok/config",
        "/Users/u/.pip/pip.conf",
        "/Users/u/.pi-hole/config",
        "/Users/u/.config/gh-dash/config.yml",
        "/Users/u/.cursorrules",
        "/tmp/.codex/settings.json",
        "/tmp/.gemini/other/oauth_creds.json",
        "repo/.cursor/rules/x.mdc",
    ] {
        for purpose in purposes {
            assert!(
                !is_sensitive_path(Path::new(path), purpose),
                "unexpected block: {path}"
            );
        }
    }
    #[cfg(windows)]
    assert!(is_sensitive_path(
        Path::new(r"C:\Users\u\.cursor\config"),
        AccessPurpose::MediaAsset
    ));
}

#[test]
fn private_cli_dirs_are_blocked_under_the_account_home_wherever_it_is_mounted() {
    let homes = vec![normalized_normal_segments(Path::new(
        "/Volumes/Data/Users/alice",
    ))];
    for path in [
        "/Volumes/Data/Users/alice/.cursor/mcp.json",
        "/Volumes/Data/Users/Alice/.GROK/config",
    ] {
        assert!(
            is_private_cli_dir_in_homes(&normalized_normal_segments(Path::new(path)), &homes),
            "expected blocked: {path}"
        );
    }
    for path in [
        "/Volumes/Data/Users/alice/repo/.cursor/rules/x.mdc",
        "/Volumes/Data/Users/bob/.cursor/mcp.json",
        "/Volumes/Data/Users/alice/.cursorrules",
    ] {
        assert!(
            !is_private_cli_dir_in_homes(&normalized_normal_segments(Path::new(path)), &homes),
            "unexpected block: {path}"
        );
    }
}

#[test]
fn browser_profile_secrets_are_blocked() {
    let chromium_roots = [
        "/Users/u/AppData/Local/Google/Chrome/User Data",
        "/Users/u/AppData/Local/Microsoft/Edge/User Data",
        "/Users/u/AppData/Local/BraveSoftware/Brave-Browser/User Data",
        "/Users/u/AppData/Local/Chromium/User Data",
        "/home/u/.config/google-chrome",
        "/home/u/.config/chromium",
        "/home/u/.config/BraveSoftware",
        "/home/u/.config/microsoft-edge",
        "/Users/u/Library/Application Support/Google/Chrome",
    ];
    let firefox_roots = [
        "/Users/u/AppData/Roaming/Mozilla/Firefox",
        "/home/u/.mozilla/firefox",
        "/Users/u/Library/Application Support/Firefox",
    ];
    let mut failures = Vec::new();
    for (roots, names) in [
        (
            &chromium_roots[..],
            &[
                "Cookies",
                "Network/Cookies",
                "Login Data",
                "Login Data For Account",
                "Web Data",
                "Local State",
            ][..],
        ),
        (
            &firefox_roots[..],
            &[
                "logins.json",
                "key4.db",
                "key3.db",
                "cookies.sqlite",
                "signons.sqlite",
            ][..],
        ),
    ] {
        for root in roots {
            for name in names {
                for sidecar in ["", "-wal", "-journal", "-shm"] {
                    let path = format!("{root}/Default/{name}{sidecar}");
                    for purpose in [
                        AccessPurpose::ExternalDocumentRead,
                        AccessPurpose::MediaAsset,
                    ] {
                        if !is_sensitive_path(Path::new(&path), purpose) {
                            failures.push(format!("{path}: {purpose:?}"));
                        }
                    }
                }
            }
            for name in ["Bookmarks", "Preferences"] {
                let path = format!("{root}/Default/{name}");
                for purpose in [
                    AccessPurpose::ExternalDocumentRead,
                    AccessPurpose::MediaAsset,
                ] {
                    assert!(
                        !is_sensitive_path(Path::new(&path), purpose),
                        "unexpected block: {path}"
                    );
                }
            }
        }
    }
    assert!(is_sensitive_path(
        Path::new("/home/u/.config/chromium/Local State"),
        AccessPurpose::MediaAsset
    ));
    assert!(!is_sensitive_path(
        Path::new("/tmp/cookies"),
        AccessPurpose::MediaAsset
    ));
    assert!(
        failures.is_empty(),
        "unblocked browser secrets: {failures:?}"
    );
}

#[test]
fn sensitive_policy_blocks_credentials_and_ntfs_suffix_tricks() {
    for path in [
        "/Users/u/.ssh/id_ed25519",
        "/Users/u/.ssh/missing",
        "/Users/u/.aws/credentials",
        "/Users/u/.gnupg/secring.gpg",
        "/Users/u/.kube/config",
        "/Users/u/.docker/config.json",
        "/Users/u/.config/gh/hosts.yml",
        "/Users/u/.config/gcloud/credentials.db",
        "/Users/u/Library/Keychains/login.keychain-db",
        "/Users/u/Library/Cookies/Cookies.binarycookies",
        "/Users/u/Library/Application Support/Google/Chrome/Default/Login Data",
        "/Users/u/AppData/Roaming/Microsoft/Credentials/vault",
        "/Users/u/AppData/Local/Microsoft/Protect/key",
        "/tmp/server.pem",
        "/tmp/tls.key",
        "/tmp/id_rsa/..",
        "/tmp/.env.",
        "/tmp/.env::$DATA",
        "/tmp/id_ed25519:stream",
        "/tmp/.SSH /config",
        "/Users/u/.netrc",
        "/Users/u/.npmrc",
        "/Users/u/service.macaroon",
        "/Users/u/vault.psafe3",
        "/Users/u/vault.enpassdb",
        "/Users/u/service-firebase-adminsdk-prod.json",
        "/Users/u/account-recovery-codes.txt",
    ] {
        assert!(
            is_sensitive_path(Path::new(path), AccessPurpose::ExternalDocumentRead),
            "expected sensitive path blocked: {path}"
        );
        assert!(
            is_sensitive_path(Path::new(path), AccessPurpose::MediaAsset),
            "expected media asset blocked: {path}"
        );
    }
    #[cfg(unix)]
    for sys in [
        "/dev/fd/3",
        "/proc/self/environ",
        "/proc/1/fd/0",
        "/etc/shadow",
        "/etc/master.passwd",
    ] {
        assert!(
            is_sensitive_path(Path::new(sys), AccessPurpose::WorkspaceDocumentRead),
            "expected system path blocked: {sys}"
        );
    }
}

#[test]
fn env_policy_allows_in_workspace_doc_read_and_templates_everywhere() {
    let env_path = Path::new("/repo/.env");
    assert!(!is_sensitive_path(
        env_path,
        AccessPurpose::WorkspaceDocumentRead
    ));
    assert!(is_sensitive_path(
        env_path,
        AccessPurpose::ExternalDocumentRead
    ));
    assert!(is_sensitive_path(env_path, AccessPurpose::MediaAsset));

    for template in [
        "/other/.env.example",
        "/other/.env.sample",
        "/other/.env.template",
    ] {
        assert!(!is_sensitive_path(
            Path::new(template),
            AccessPurpose::ExternalDocumentRead
        ));
        assert!(!is_sensitive_path(
            Path::new(template),
            AccessPurpose::MediaAsset
        ));
    }

    // Hidden non-secret dot-folders like `.gestalt/` are always allowed.
    for ok in [
        "/Users/u/.gestalt/doc.md",
        "/Users/u/.gestalt/shot.png",
        "/Users/u/Developer/iosforge/preview.png",
        "/tmp/rendered-sheet.png",
    ] {
        assert!(!is_sensitive_path(
            Path::new(ok),
            AccessPurpose::ExternalDocumentRead
        ));
        assert!(!is_sensitive_path(Path::new(ok), AccessPurpose::MediaAsset));
    }
}

/// RC-DOC (Windows normalization, before realpath): NTFS answers an 8.3 alias (`SSH~1` for
/// `.ssh`, `ID_ED2~1.PUB` for `id_ed25519.pub`) as the long name, so the lexical check refuses an
/// alias that could stand for a secret name instead of leaving it to the canonical check (which
/// would make the refusal an existence oracle). Segments are lowercased before the check.
#[test]
fn windows_short_name_aliases_of_secrets_are_refused_before_realpath() {
    for path in [
        "/Users/u/SSH~1/config",
        "/Users/u/ssh~2/known_hosts",
        "/Users/u/AWS~1/credentials",
        "/Users/u/GNUPG~1/pubring.kbx",
        "/Users/u/DOCKER~1/config.json",
        "/Users/u/PASSWO~1/x.gpg",
        "/Users/u/1PASSW~1/data",
        "/tmp/ID_ED2~1",
        "/tmp/ID_ED2~1.PUB",
        "/tmp/ID_ECD~1",
        "/Users/u/GIT-CR~1",
        "/Users/u/NETRC~1",
        "/repo/GIT~2/config",
        "/other/ENV~1.LOC",
        "/other/ENV~1",
        "/Users/u/CONFIG~1/gh/hosts.yml",
        "/tmp/SOMETH~1.PEM",
        "/tmp/LOGIN~1.KEY",
        "/tmp/VAULT~1.KDB",
        "/tmp/RECIPI~1.AGE",
    ] {
        for purpose in [
            AccessPurpose::ExternalDocumentRead,
            AccessPurpose::MediaAsset,
        ] {
            assert!(
                is_sensitive_path(Path::new(path), purpose),
                "expected alias blocked: {path} {purpose:?}"
            );
        }
    }
    // An in-workspace `.env` alias reads like the `.env` it names; template aliases stay readable.
    assert!(!is_sensitive_path(
        Path::new("/repo/ENV~1.LOC"),
        AccessPurpose::WorkspaceDocumentRead
    ));
    for ok in [
        "/Users/u/PROGRA~1/x.png",
        "/Users/u/DOCUME~1/report.txt",
        "/tmp/README~1.MD",
        "/tmp/name~x/a.png",
        "/tmp/SSHFOO~1/a.png",
        "/tmp/IMAGE~1.PNG",
        "/other/ENV~1.EXA",
        "/other/ENV~1.SAM",
        "/other/ENV~1.TEM",
    ] {
        assert!(
            !is_sensitive_path(Path::new(ok), AccessPurpose::MediaAsset),
            "unexpected block: {ok}"
        );
    }
}

#[test]
fn internal_subpath_classification_is_thread_scoped() {
    let scope = ThreadInternalScope {
        thread_id: Some("thr-a".into()),
        antigravity_brain_rel: Some(vec![
            "providers".into(),
            "antigravity".into(),
            "deadbeef".into(),
            "antigravity-acp".into(),
            "brain".into(),
            "01234567-89ab-cdef-0123-456789abcdef".into(),
        ]),
    };
    let segs = |parts: &[&str]| {
        parts
            .iter()
            .map(|s| normalize_segment(s))
            .collect::<Vec<_>>()
    };

    assert_eq!(
        classify_internal_subpath(&segs(&["skills", "dev", "SKILL.md"]), None),
        InternalSubpathKind::UserReadable
    );
    assert_eq!(
        classify_internal_subpath(&segs(&["memory", "USER.md"]), None),
        InternalSubpathKind::UserReadable
    );
    assert_eq!(
        classify_internal_subpath(&segs(&["secrets", "token"]), Some(&scope)),
        InternalSubpathKind::Secret
    );
    assert_eq!(
        classify_internal_subpath(
            &segs(&["threads", "thr-a", "artifacts", "plan.md"]),
            Some(&scope)
        ),
        InternalSubpathKind::UserReadable
    );
    assert_eq!(
        classify_internal_subpath(&segs(&["threads", "thr-a", "card.json"]), Some(&scope)),
        InternalSubpathKind::Secret
    );
    assert_eq!(
        classify_internal_subpath(
            &segs(&["threads", "thr-b", "artifacts", "plan.md"]),
            Some(&scope)
        ),
        InternalSubpathKind::Secret
    );
    assert_eq!(
        classify_internal_subpath(&segs(&["threads", "thr-a"]), Some(&scope)),
        InternalSubpathKind::AllowedPrefix
    );
    assert_eq!(
        classify_internal_subpath(
            &segs(&[
                "providers",
                "antigravity",
                "deadbeef",
                "antigravity-acp",
                "brain",
                "01234567-89ab-cdef-0123-456789abcdef",
                "spec.md"
            ]),
            Some(&scope)
        ),
        InternalSubpathKind::UserReadable
    );
    assert_eq!(
        classify_internal_subpath(
            &segs(&[
                "providers",
                "antigravity",
                "deadbeef",
                "antigravity-acp",
                "brain",
                "01234567-89ab-cdef-0123-456789abcdef",
                ".system_generated",
                "logs",
                "transcript.jsonl"
            ]),
            Some(&scope)
        ),
        InternalSubpathKind::Secret
    );
    assert_eq!(
        classify_internal_subpath(
            &segs(&[
                "providers",
                "antigravity",
                "deadbeef",
                "antigravity-acp",
                "acp_token.json"
            ]),
            Some(&scope)
        ),
        InternalSubpathKind::Secret
    );
}
