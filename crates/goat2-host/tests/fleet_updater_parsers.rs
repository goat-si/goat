//! Pure fleet updater parsers: SSH host aliases, ~/.ssh/config hosts, OpenCodex role and sync
//! output, and the combined remote runtime probe (moved out of the goat2-host facade, PART_HOT).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::fleet_update::OpenCodexRole;
use goat2_host::service::fleet_updater::{
    is_valid_ssh_host_alias, parse_combined_remote_runtimes_output, parse_opencodex_role_from_json,
    parse_opencodex_sync_models_count, parse_ssh_config_hosts,
};

#[test]
fn ssh_host_validation_and_parsers_work_fail_closed() {
    assert!(is_valid_ssh_host_alias("mac-studio"));
    assert!(is_valid_ssh_host_alias("ubuntu@10.0.0.5"));
    assert!(!is_valid_ssh_host_alias(""));
    assert!(!is_valid_ssh_host_alias("-oProxyCommand=id"));
    assert!(!is_valid_ssh_host_alias("box;rm -rf /"));
    assert!(!is_valid_ssh_host_alias("host with space"));

    let cfg = r"
# Comment line
Host *
  ServerAliveInterval 60
Host mac-studio lidge-01 *.internal !excluded -bad
  User ubuntu
Host=gpu-box
  HostName 10.0.0.9
";
    assert_eq!(
        parse_ssh_config_hosts(cfg),
        vec!["mac-studio", "lidge-01", "gpu-box"]
    );

    assert_eq!(
        parse_opencodex_role_from_json(r#"{"link":{"role":"home"}}"#),
        Some(OpenCodexRole::Home)
    );
    assert_eq!(
        parse_opencodex_role_from_json(r#"{"link":{"role":"child"}}"#),
        Some(OpenCodexRole::Child)
    );
    assert_eq!(
        parse_opencodex_role_from_json(r#"{"link":{"role":"none"}}"#),
        None
    );

    assert_eq!(
        parse_opencodex_sync_models_count(r#"{"modelsLoaded":12}"#),
        12
    );
    assert_eq!(
        parse_opencodex_sync_models_count(r#"{"models":["a","b","c"]}"#),
        3
    );
    assert_eq!(
        parse_opencodex_sync_models_count("Loaded 7 models into Codex"),
        7
    );

    let combined = "\
RUNTIME\tcodex\tcodex-cli 0.167.2\n\
RUNTIME\tclaude\t2.1.0 (Claude Code)\n\
RUNTIME\topencodex\tocx 2.98.0\n\
OCX_ROLE\t{\"link\":{\"role\":\"child\"}}\n";
    let (versions, role) = parse_combined_remote_runtimes_output(combined);
    assert_eq!(
        versions,
        vec![
            ("codex".to_string(), "0.167.2".to_string()),
            ("claude".to_string(), "2.1.0".to_string()),
            ("opencodex".to_string(), "2.98.0".to_string()),
        ]
    );
    assert_eq!(role, Some(OpenCodexRole::Child));
}
