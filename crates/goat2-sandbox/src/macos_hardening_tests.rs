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
