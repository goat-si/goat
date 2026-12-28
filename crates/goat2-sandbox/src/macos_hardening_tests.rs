use std::path::PathBuf;

use super::*;

#[test]
fn seatbelt_denies_file_link_and_file_clone_globally_when_read_only() {
    let mut policy = SandboxPolicy::default();
    policy.read_paths.push(PathBuf::from("/usr/bin"));
    policy.read_paths.push(PathBuf::from("/Users/alice/docs"));

    let profile = compile_seatbelt_profile_for_homes(&policy, &["/Users/alice".into()]).unwrap();

    let read_pos = profile
        .find("(allow file-read* (subpath \"/usr/bin\"))\n")
        .expect("read allow must exist");
    let deny_link_pos = profile
        .find("(deny file-link)\n")
        .expect("global deny file-link must exist");
    let deny_clone_pos = profile
        .find("(deny file-clone)\n")
        .expect("global deny file-clone must exist");

    assert!(deny_link_pos > read_pos);
    assert!(deny_clone_pos > read_pos);
    assert!(
        !profile.contains("(allow file-link"),
        "read-only policy must emit zero file-link allows:\n{profile}"
    );
    assert!(
        !profile.contains("(allow file-clone"),
        "read-only policy must emit zero file-clone allows:\n{profile}"
    );
}

#[test]
fn seatbelt_scopes_file_link_and_file_clone_to_write_paths_and_denies_credentials_last() {
    let mut policy = SandboxPolicy::default();
    policy.read_paths.push(PathBuf::from("/usr/bin"));
    policy.read_paths.push(PathBuf::from("/Users/alice"));
    policy
        .write_paths
        .push(PathBuf::from("/Users/alice/.goat2/worktrees/proj/lane-1"));
    policy.masked_paths.push(PathBuf::from(
        "/Users/alice/.goat2/worktrees/proj/lane-1/.env",
    ));

    let profile = compile_seatbelt_profile_for_homes(&policy, &["/Users/alice".into()]).unwrap();

    let deny_link_pos = profile
        .find("(deny file-link)\n")
        .expect("global deny file-link");
    let deny_clone_pos = profile
        .find("(deny file-clone)\n")
        .expect("global deny file-clone");

    // Writable worktree gets scoped file-link / file-clone allow AFTER the global deny.
    let allow_wt_link =
        "(allow file-link (subpath \"/Users/alice/.goat2/worktrees/proj/lane-1\"))\n";
    let allow_wt_clone =
        "(allow file-clone (subpath \"/Users/alice/.goat2/worktrees/proj/lane-1\"))\n";
    let allow_wt_link_pos = profile
        .find(allow_wt_link)
        .expect("writable worktree must allow internal file-link");
    let allow_wt_clone_pos = profile
        .find(allow_wt_clone)
        .expect("writable worktree must allow internal file-clone");
    assert!(allow_wt_link_pos > deny_link_pos);
    assert!(allow_wt_clone_pos > deny_clone_pos);

    // Read-only paths must NEVER receive file-link or file-clone allows.
    assert!(!profile.contains("(allow file-link (subpath \"/usr/bin\"))\n"));
    assert!(!profile.contains("(allow file-clone (subpath \"/usr/bin\"))\n"));
    assert!(!profile.contains("(allow file-link (subpath \"/Users/alice\"))\n"));
    assert!(!profile.contains("(allow file-clone (subpath \"/Users/alice\"))\n"));

    // Masked credentials (including explicit masked file inside the writable worktree and
    // `~/.goat2/audit`) must receive trailing file-link/file-clone denies AFTER the worktree allow.
    let deny_env_link =
        "(deny file-link (literal \"/Users/alice/.goat2/worktrees/proj/lane-1/.env\"))\n";
    let deny_env_clone =
        "(deny file-clone (literal \"/Users/alice/.goat2/worktrees/proj/lane-1/.env\"))\n";
    let deny_env_link_pos = profile
        .find(deny_env_link)
        .expect("explicit masked file inside worktree must deny file-link");
    let deny_env_clone_pos = profile
        .find(deny_env_clone)
        .expect("explicit masked file inside worktree must deny file-clone");
    assert!(deny_env_link_pos > allow_wt_link_pos);
    assert!(deny_env_clone_pos > allow_wt_clone_pos);

    // Audit log directory is also masked from reads/writes/links/clones.
    assert!(profile.contains("(deny file-read* (subpath \"/Users/alice/.goat2/audit\"))\n"));
    assert!(profile.contains("(deny file-link (subpath \"/Users/alice/.goat2/audit\"))\n"));
    assert!(profile.contains("(deny file-clone (subpath \"/Users/alice/.goat2/audit\"))\n"));
}
#[test]
fn seatbelt_denies_control_files_after_every_allow_even_when_they_do_not_exist() {
    let mut policy = SandboxPolicy::default();
    policy.write_paths.push(PathBuf::from("/tmp/ws.1"));
    let profile = compile_seatbelt_profile_for_homes(&policy, &[]).unwrap();
    let last_allow = profile.rfind("(allow file-").unwrap();
    for name in [".git", ".goat2", ".claude", ".cursor"] {
        for root in [
            "/tmp/ws.1",
            "/private/tmp/ws.1",
            "/System/Volumes/Data/tmp/ws.1",
        ] {
            for operation in ["file-write*", "file-link", "file-clone"] {
                let rule = format!("(deny {operation} (subpath \"{root}/{name}\"))\n");
                let at = profile
                    .find(&rule)
                    .unwrap_or_else(|| panic!("missing {rule}"));
                assert!(at > last_allow, "{rule} comes before an allow");
            }
        }
    }
    // The name in another case is the same folder on most Macs.
    for root in [
        r"/[tT][mM][pP]",
        r"/[pP][rR][iI][vV][aA][tT][eE]/[tT][mM][pP]",
        r"/[sS][yY][sS][tT][eE][mM]/[vV][oO][lL][uU][mM][eE][sS]/[dD][aA][tT][aA]/[tT][mM][pP]",
    ] {
        assert_caseless_deny(&profile, &format!(r"{root}/[wW][sS]\.1/\.[gG][iI][tT]"));
    }
}

/// The caseless rules of a folder deny every kind of write to exactly the name `regex` stands for.
fn assert_caseless_deny(profile: &str, regex: &str) {
    for operation in ["file-write*", "file-link", "file-clone"] {
        let start = format!("(deny {operation} (regex #\"^(");
        let found = profile.lines().any(|line| {
            line.strip_prefix(&start)
                .and_then(|rest| rest.strip_suffix(")(/|$)\"))"))
                .is_some_and(|names| names.split('|').any(|name| name == regex))
        });
        assert!(
            found,
            "no caseless {operation} rule for {regex} in\n{profile}"
        );
    }
}

/// Like `/tmp` on a Mac, which is a link to `/private/tmp`.
#[cfg(unix)]
#[test]
fn seatbelt_ignores_case_under_every_name_of_a_linked_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(base.join("real/1")).unwrap();
    std::os::unix::fs::symlink("real", base.join("link")).unwrap();
    let policy = SandboxPolicy {
        write_paths: vec![base.join("link/1")],
        ..Default::default()
    };
    let profile = compile_seatbelt_profile_for_homes(&policy, &[]).unwrap();
    let base = caseless(base.to_str().unwrap());
    for name in ["[rR][eE][aA][lL]", "[lL][iI][nN][kK]"] {
        assert_caseless_deny(&profile, &format!(r"{base}/{name}/1/\.[gG][iI][tT]"));
    }
}

#[cfg(unix)]
fn caseless(path: &str) -> String {
    path.chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' => {
                format!("[{}{}]", ch.to_ascii_lowercase(), ch.to_ascii_uppercase())
            }
            '0'..='9' | '/' | '-' | '_' => ch.to_string(),
            _ => format!("\\{ch}"),
        })
        .collect()
}

#[test]
fn seatbelt_protects_an_existing_repository_and_the_folders_above_its_control_files() {
    let dir = tempfile::tempdir().unwrap();
    let ws = std::fs::canonicalize(dir.path()).unwrap();
    let git = ws.join(".git");
    for name in ["objects", "refs", "hooks", "worktrees/one"] {
        std::fs::create_dir_all(git.join(name)).unwrap();
    }
    std::fs::write(git.join("HEAD"), "ref: refs/heads/trunk\n").unwrap();
    std::fs::write(git.join("worktrees/one/commondir"), "../..\n").unwrap();
    std::fs::write(git.join("worktrees/one/gitdir"), "/x/.git\n").unwrap();
    let policy = SandboxPolicy {
        write_paths: vec![ws],
        ..Default::default()
    };
    // A whole profile takes no Windows path. The rules for a repository on this disk are made the same way.
    #[cfg(windows)]
    let profile = {
        assert!(compile_seatbelt_profile_for_homes(&policy, &[]).is_err());
        workspace_protection_rules(&policy).unwrap()
    };
    #[cfg(not(windows))]
    let profile = compile_seatbelt_profile_for_homes(&policy, &[]).unwrap();
    // As the resolver writes it, with the separators of the system this runs on.
    let git = crate::workspace_protect::real_root(&git).unwrap();
    let rule = |operation: &str, matcher: &str, name: &str| {
        let path = format!("{}{name}", git.display()).replace('/', std::path::MAIN_SEPARATOR_STR);
        let path = escape_sbpl_string(&path).unwrap();
        format!("(deny {operation} ({matcher} \"{path}\"))\n")
    };
    assert!(profile.contains(&rule("file-write*", "subpath", "/hooks")));
    for name in [
        "/config",
        "/config.worktree",
        "/info/attributes",
        "/commondir",
        "/worktrees/one/commondir",
        "/worktrees/one/gitdir",
    ] {
        assert!(
            profile.contains(&rule("file-write*", "literal", name)),
            "{name}"
        );
        assert!(
            profile.contains(&rule("file-link", "literal", name)),
            "{name}"
        );
    }
    for name in ["", "/objects", "/refs", "/worktrees", "/worktrees/one"] {
        assert!(
            profile.contains(&rule("file-write-unlink", "literal", name)),
            "{name}"
        );
    }
    for name in ["", "/index", "/objects", "/refs", "/HEAD"] {
        assert!(
            !profile.contains(&rule("file-write*", "literal", name)),
            "{name}"
        );
        assert!(
            !profile.contains(&rule("file-write*", "subpath", name)),
            "{name}"
        );
    }
}

#[test]
fn seatbelt_opens_only_the_named_loopback_ports() {
    for network in [
        NetworkPolicy::LoopbackOnly {
            allow_local_ports: vec![3000, 5173],
        },
        NetworkPolicy::ProxyOnly {
            proxy_port: Some(8080),
            proxy_socket: None,
            allow_local_ports: vec![3000, 5173],
        },
    ] {
        let policy = SandboxPolicy {
            network,
            ..Default::default()
        };
        let profile = compile_seatbelt_profile_for_homes(&policy, &[]).unwrap();
        assert!(!profile.contains("localhost:*"));
        for port in [3000, 5173] {
            for rule in [
                format!("(allow network-outbound (remote tcp \"localhost:{port}\"))\n"),
                format!("(allow network-bind (local tcp \"localhost:{port}\"))\n"),
                format!("(allow network-inbound (local tcp \"localhost:{port}\"))\n"),
            ] {
                assert!(profile.contains(&rule), "{rule}");
            }
        }
    }
}

/// A profile for the real home of whoever runs this. Before, it opened folders for which macOS asks the person, and in
/// a service that never ended.
#[test]
fn a_profile_for_the_real_home_is_made_without_waiting() {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(compile_seatbelt_profile(&SandboxPolicy::default())));
    let made = receiver.recv_timeout(std::time::Duration::from_secs(30));
    assert!(made.expect("still waiting after 30 seconds").is_ok());
}

#[test]
fn seatbelt_denies_credential_names_after_every_allow() {
    let mut policy = SandboxPolicy::default();
    policy
        .write_paths
        .push(PathBuf::from("/Users/alice/Documents/project"));
    let homes = ["/Users/alice".to_string()];
    let profile = compile_seatbelt_profile_for_homes(&policy, &homes).unwrap();
    let rule = profile
        .lines()
        .find(|line| line.contains("(regex #\"^/System/Volumes/Data/Users/alice/((["))
        .expect("rule for names under the firmlink");
    assert!(profile.find(rule) > profile.rfind("(allow file-"));
    for operation in [
        "file-read*",
        "file-write*",
        "file-link",
        "file-clone",
        "file-map-executable",
    ] {
        assert!(rule.contains(operation), "{operation}");
    }
    let names = crate::credentials::UNIX_CREDENTIAL_FILES
        .iter()
        .chain(crate::credentials::WINDOWS_CREDENTIAL_FILES)
        .filter(|name| !name.contains(['/', '\\']))
        .chain(crate::credentials::SENSITIVE_CREDENTIAL_FILE_PATTERNS)
        .chain(crate::credentials::SENSITIVE_CREDENTIAL_FILE_SUBSTRINGS);
    for name in names {
        assert!(
            rule.contains(&workspace::regex_text(name, true).unwrap()),
            "{name}"
        );
    }
    for folder in crate::credential_scan::USER_CONTENT_FOLDERS {
        let folder = workspace::regex_text(folder, true).unwrap();
        assert!(rule.contains(&folder), "{folder}");
    }
    // The profile reader takes no longer string.
    let longest = rule.split('"').map(str::len).max();
    assert!(longest < Some(1024), "{longest:?}");
}

/// A writable path under several names, as the temporary folder of macOS has them.
#[test]
fn rules_for_long_workspace_names_stay_readable() {
    let root = format!("/var/folders/{}", "long-name/".repeat(7));
    let policy = SandboxPolicy {
        write_paths: vec![PathBuf::from(&root)],
        ..Default::default()
    };
    let profile = compile_seatbelt_profile_for_homes(&policy, &[]).unwrap();
    let longest = profile.split('"').map(str::len).max();
    assert!(longest < Some(1024), "{longest:?}");
    for prefix in ["", "/private", "/System/Volumes/Data"] {
        let name = workspace::regex_text(&format!("{prefix}{root}.goat2"), true).unwrap();
        assert_caseless_deny(&profile, &name);
    }
}

/// Service accounts can have the root folder as their home.
#[test]
fn credential_names_are_denied_in_a_home_that_is_the_root_folder() {
    let profile =
        compile_seatbelt_profile_for_homes(&SandboxPolicy::default(), &["/".into()]).unwrap();
    assert!(profile.contains("(regex #\"^/(([aA]"), "{profile}");
    assert!(!profile.contains("^//"));
}
