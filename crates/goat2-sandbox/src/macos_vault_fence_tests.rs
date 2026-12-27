//! The profile as text. Only a Mac can load it.

use super::*;
use crate::vault_fence::{FenceMount, HiddenKind};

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
                kind: HiddenKind::File,
            },
            FenceMount::Protect {
                path: "/Users/a/apps/goat".into(),
            },
            FenceMount::Pin {
                path: "/Users/a/to-disk".into(),
                link: true,
            },
        ],
        hidden: Vec::new(),
        aliases: Vec::new(),
        denied: vec![data.join("secrets"), data.join("settings.json")],
        host_program: "/Users/a/apps/goat/goat2-host".into(),
        denied_loopback_ports: vec![4100, 4101],
        startup: vec!["/Users/a/.zshrc".into(), "/Users/a/.ssh/config".into()],
        missing_parents: vec!["/Users/a/.ssh".into()],
        denied_prefixes: vec!["/private/tmp/goat2-cdp-".into()],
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
        ("file-read-data", "/Users/a/.zprofile", "allow"),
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
        // A link in its place would lead a later session, or the host, somewhere else.
        ("file-write-unlink", "/Users/a/.goat2/worktrees", "deny"),
        ("file-write-unlink", "/Users/a/.goat2/worktrees/w", "allow"),
        (
            "file-write-unlink",
            "/Users/a/.goat2/provider-homes/c2",
            "deny",
        ),
        ("network-outbound", "/private/var/run/bus", "deny"),
        ("file-write-unlink", "/Users/a", "deny"),
        ("file-write-unlink", "/Users/a/project", "allow"),
        // The installed programs, and what leads to them.
        ("file-read-data", "/Users/a/apps/goat/host", "allow"),
        ("file-write-data", "/Users/a/apps/goat/host", "deny"),
        ("file-write-create", "/Users/a/apps/goat/new", "deny"),
        ("file-link", "/Users/a/apps/goat/host", "deny"),
        ("file-write-unlink", "/Users/a/apps/goat", "deny"),
        ("file-write-unlink", "/Users/a/apps", "deny"),
        ("file-write-create", "/Users/a/apps/other", "allow"),
        ("file-write-unlink", "/Users/a/to-disk", "deny"),
        ("file-clone", "/Users/a/apps/goat/host", "allow"),
        // The kernel asks once for a whole folder, so a clone of one above shows what is hidden in it.
        ("file-clone", "/Users/a", "deny"),
        ("file-clone", "/System/Volumes/Data/Users/a", "deny"),
        ("file-clone", "/System/Volumes/Data", "deny"),
        ("file-clone", "/", "deny"),
        ("file-clone", "/private/var/run", "deny"),
        ("file-clone", "/private/tmp", "deny"),
        ("file-clone", "/Users/a/.goat2/provider-homes", "deny"),
        ("file-clone", "/Users/a/project", "allow"),
        ("file-clone", "/Users/a/.goat2/worktrees/w", "allow"),
        ("file-clone", "/Users/a/to-disk", "allow"),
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
    for starter in [
        "com.apple.CoreSimulator.",
        "com.apple.dt.previewsd",
        "com.apple.testmanagerd",
        "com.apple.siri.VoiceShortcuts",
    ] {
        let rule = format!("(deny mach-lookup (global-name-prefix \"{starter}\"))\n");
        assert!(profile.contains(&rule), "{starter}");
    }
    for port in [4100, 4101] {
        let rule = format!("(deny network-outbound (remote ip \"*:{port}\"))\n");
        assert!(profile.contains(&rule), "{port}");
    }

    let open = FencePlan {
        denied_loopback_ports: Vec::new(),
        ..plan()
    };
    assert!(
        !compile_vault_fence_profile(&open)
            .unwrap()
            .contains("remote ip")
    );
}

/// The profile allows by default, so each of these must be there, and nothing after it may allow it again.
#[test]
fn an_older_state_of_the_disk_cannot_be_mounted() {
    let profile = compile_vault_fence_profile(&plan()).unwrap();
    assert!(profile.contains("\n(deny fs-snapshot-mount)\n"));
}

#[test]
fn nothing_starts_outside_the_profile_and_other_processes_stay_closed() {
    let profile = compile_vault_fence_profile(&plan()).unwrap();
    let rules = |name: &str| -> Vec<&str> {
        (profile.lines())
            .filter(|line| line.split([' ', '(', ')']).any(|word| word == name))
            .collect()
    };
    for operation in ["job-creation", "lsopen", "appleevent-send"] {
        assert_eq!(rules(operation), [format!("(deny {operation})")]);
    }
    for operation in [
        "process-info*",
        "mach-priv-task-port",
        "mach-task-read",
        "mach-task-inspect",
    ] {
        assert_eq!(
            rules(operation),
            [
                format!("(deny {operation})"),
                format!("(allow {operation} (target same-sandbox))"),
            ]
        );
    }
}

#[test]
fn a_linked_data_folder_is_denied_under_both_names_and_odd_paths_cannot_add_rules() {
    let linked = FencePlan {
        aliases: vec![("/Users/a/links/goat".into(), "/Users/a/.goat2".into())],
        ..plan()
    };
    let profile = compile_vault_fence_profile(&linked).unwrap();
    for path in ["/Users/a/links/goat/secrets/x", "/Users/a/.goat2/secrets/x"] {
        assert_eq!(decision(&profile, "file-read-data", path), "deny", "{path}");
    }
    // Whoever moves the link or the folder it is in decides what the next session hides.
    for path in ["/Users/a/links/goat", "/Users/a/links"] {
        let answer = decision(&profile, "file-write-unlink", path);
        assert_eq!(answer, "deny", "{path}");
    }

    let mut quoted = plan();
    quoted.denied_prefixes = vec!["/y\"))(allow default)".into()];
    quoted.denied = vec!["/x\"))(allow default)".into()];
    let profile = compile_vault_fence_profile(&quoted).unwrap();
    assert!(profile.contains(r#"(subpath "/x\"))(allow default)")"#));
    assert!(profile.contains(r#"(prefix "/y\"))(allow default)")"#));
    quoted.denied = vec!["/x\n(allow default)".into()];
    assert!(compile_vault_fence_profile(&quoted).is_err());
}

/// The agent inherits GOAT's permission to control this Mac, so the profile has to close each way to use it.
#[test]
fn other_programs_get_no_input_from_the_agent() {
    let profile = compile_vault_fence_profile(&plan()).unwrap();
    for rule in [
        "(deny hid-control)",
        "(deny mach-lookup (local-name \"com.apple.axserver\"))",
        "(deny mach-lookup (global-name-prefix \"com.apple.iphone.axserver\"))",
        "(deny mach-lookup (global-name \"com.apple.windowserver.active\"))",
    ] {
        assert!(profile.lines().any(|line| line == rule), "{rule}");
    }
}

#[test]
fn startup_files_cannot_be_changed_created_or_moved_into_place() {
    let profile = compile_vault_fence_profile(&plan()).unwrap();
    for (operation, path, expected) in [
        ("file-read-data", "/Users/a/.zshrc", "allow"),
        ("file-write-data", "/Users/a/.zshrc", "deny"),
        ("file-write-create", "/Users/a/.zshrc", "deny"),
        ("file-write-unlink", "/Users/a/.zshrc", "deny"),
        ("file-link", "/Users/a/.zshrc", "deny"),
        ("file-write-create", "/Users/a/.ssh/config", "deny"),
        ("file-write-create", "/Users/a/.ssh", "deny"),
        ("file-write-create", "/Users/a/.ssh/known_hosts", "allow"),
        ("file-write-create", "/Users/a/project", "allow"),
        // The folder on the way there.
        ("file-write-unlink", "/Users/a", "deny"),
    ] {
        assert_eq!(
            decision(&profile, operation, path),
            expected,
            "{operation} {path}"
        );
    }
}
