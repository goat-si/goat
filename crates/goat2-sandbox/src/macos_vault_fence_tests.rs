//! The profile as text. Only a Mac can load it.

use super::*;
use crate::vault_fence::FenceMount;

fn plan() -> FencePlan {
    let data = PathBuf::from("/Users/a/.goat2");
    FencePlan {
        mounts: vec![
            FenceMount::Cover { path: data.clone() },
            FenceMount::Show {
                path: data.join("threads"),
                read_only: true,
                create: true,
            },
            FenceMount::Show {
                path: data.join("worktrees"),
                read_only: false,
                create: true,
            },
            FenceMount::Show {
                path: data.join("provider-homes/c2"),
                read_only: false,
                create: true,
            },
            FenceMount::Hide {
                path: "/private/var/run/bus".into(),
                directory: false,
            },
        ],
        hidden: Vec::new(),
        aliases: Vec::new(),
        denied: vec![data.join("secrets"), data.join("settings.json")],
        denied_loopback_port: Some(4100),
    }
}

/// The last rule for `operation` whose path matcher covers `path`, as Seatbelt decides.
fn decision(profile: &str, operation: &str, path: &str) -> &'static str {
    let mut answer = "allow";
    for line in profile.lines() {
        let Some((head, name)) = line.split_once(" \"") else {
            continue;
        };
        let name = name.trim_end_matches(['"', ')']);
        let mut words = head.trim_start_matches('(').split(' ');
        let (action, rule, matcher) = (words.next(), words.next(), words.next());
        let applies = match rule {
            Some(rule) if rule.ends_with('*') => operation.starts_with(rule.trim_end_matches('*')),
            rule => rule == Some(operation),
        };
        let covers = match matcher {
            Some("(subpath") => Path::new(path).starts_with(name),
            Some("(literal") => path == name,
            _ => false,
        };
        if applies && covers {
            answer = if action == Some("deny") {
                "deny"
            } else {
                "allow"
            };
        }
    }
    answer
}

#[test]
fn the_last_matching_rule_hides_everything_but_the_visible_folders() {
    let profile = compile_vault_fence_profile(&plan()).unwrap();
    assert!(profile.starts_with("(version 1)\n(allow default)\n"));
    for (operation, path, expected) in [
        ("file-read-data", "/Users/a/.zshrc", "allow"),
        ("file-read-data", "/Users/a/.goat2", "deny"),
        ("file-read-metadata", "/Users/a/.goat2", "allow"),
        ("file-read-data", "/Users/a/.goat2/settings.json", "deny"),
        (
            "file-read-metadata",
            "/Users/a/.goat2/settings.json",
            "deny",
        ),
        ("file-write-create", "/Users/a/.goat2/settings.json", "deny"),
        ("file-read-data", "/Users/a/.goat2/added-later/x", "deny"),
        (
            "file-read-data",
            "/System/Volumes/Data/Users/a/.goat2/secrets/x",
            "deny",
        ),
        ("file-link", "/Users/a/.goat2/secrets/x", "deny"),
        ("file-clone", "/Users/a/.goat2/secrets/x", "deny"),
        (
            "network-outbound",
            "/Users/a/.goat2/run/bridge.sock",
            "deny",
        ),
        ("file-read-data", "/Users/a/.goat2/worktrees/w/x", "allow"),
        (
            "file-write-create",
            "/Users/a/.goat2/worktrees/w/x",
            "allow",
        ),
        ("file-read-data", "/Users/a/.goat2/threads/t/x", "allow"),
        ("file-write-create", "/Users/a/.goat2/threads/t/x", "deny"),
        (
            "file-read-metadata",
            "/Users/a/.goat2/provider-homes",
            "allow",
        ),
        ("file-read-data", "/Users/a/.goat2/provider-homes", "deny"),
        (
            "file-read-data",
            "/Users/a/.goat2/provider-homes/c1/x",
            "deny",
        ),
        (
            "file-write-create",
            "/Users/a/.goat2/provider-homes/c2/x",
            "allow",
        ),
        ("network-outbound", "/private/var/run/bus", "deny"),
        ("file-write-unlink", "/Users/a", "deny"),
        ("file-write-unlink", "/Users/a/project", "allow"),
    ] {
        assert_eq!(
            decision(&profile, operation, path),
            expected,
            "{operation} {path}"
        );
    }
}

#[test]
fn keychain_services_and_the_host_port_are_denied() {
    let profile = compile_vault_fence_profile(&plan()).unwrap();
    for service in [
        "com.apple.SecurityServer",
        "com.apple.secd",
        "com.apple.securityd.xpc",
    ] {
        let rule = format!("(deny mach-lookup (global-name \"{service}\"))\n");
        assert!(profile.contains(&rule), "{service}");
    }
    assert!(profile.contains("(deny network-outbound (remote ip \"*:4100\"))\n"));

    let open = FencePlan {
        denied_loopback_port: None,
        ..plan()
    };
    assert!(
        !compile_vault_fence_profile(&open)
            .unwrap()
            .contains("remote ip")
    );
}

#[test]
fn a_linked_data_folder_is_denied_under_both_names_and_odd_paths_cannot_add_rules() {
    let linked = FencePlan {
        aliases: vec![("/Users/a/link".into(), "/Users/a/.goat2".into())],
        ..plan()
    };
    let profile = compile_vault_fence_profile(&linked).unwrap();
    for path in ["/Users/a/link/secrets/x", "/Users/a/.goat2/secrets/x"] {
        assert_eq!(decision(&profile, "file-read-data", path), "deny", "{path}");
    }

    let mut quoted = plan();
    quoted.denied = vec!["/x\"))(allow default)".into()];
    let profile = compile_vault_fence_profile(&quoted).unwrap();
    assert!(profile.contains(r#"(subpath "/x\"))(allow default)")"#));
    quoted.denied = vec!["/x\n(allow default)".into()];
    assert!(compile_vault_fence_profile(&quoted).is_err());
}
