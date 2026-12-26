//! Pure fleet updater parsers: SSH host aliases, ~/.ssh/config hosts, OpenCodex role and sync
//! output, and the runtime install probe (moved out of the goat2-host facade, PART_HOT).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::fleet_update::OpenCodexRole;
use goat2_host::service::fleet_updater::{
    is_valid_ssh_host_alias, parse_opencodex_role_from_json, parse_opencodex_sync_models_count,
    parse_ssh_config_hosts,
};
use goat2_host::service::runtime_install::{InstallKind, installs, parse_probe};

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

    assert_eq!(
        parse_opencodex_role_from_json("{\"link\":{\"role\":\"child\"}}"),
        Some(OpenCodexRole::Child)
    );
    assert_eq!(
        parse_opencodex_role_from_json(
            "(node:1234) ExperimentalWarning: test\n{\"schemaVersion\":1,\"runtimeRole\":\"client\"}\n"
        ),
        Some(OpenCodexRole::Child)
    );
    assert_eq!(
        parse_opencodex_role_from_json("\x1b[33mnotice\x1b[0m\n{\"link\":{\"role\":\"home\"}}\n"),
        Some(OpenCodexRole::Home)
    );
    assert_eq!(
        parse_opencodex_role_from_json("{\"runtimeRole\":\"standalone\"}"),
        None
    );

    let probe = "\
REC\tPATH\t/home/u/.local/bin:/usr/bin\n\
CAND\tcodex\tpath\t/home/u/.local/bin/codex\t/home/u/.codex/packages/standalone/releases/0.167.2/bin/codex\tcodex-cli 0.167.2\n\
CAND\tagy\tpath\t/home/u/.local/bin/agy\t/home/u/.local/bin/agy\t1.5.22\n\
CAND\tbogus name\tpath\t/x\t/x\t1\n\
PLATFORM\tLinux\tx86_64\t0\n";
    let facts = parse_probe(probe);
    assert_eq!(
        facts.record.as_ref().map(|r| r.login_path.as_str()),
        Some("/home/u/.local/bin:/usr/bin")
    );
    let rows = installs(&facts);
    let kinds: Vec<(&str, &InstallKind)> = rows.iter().map(|r| (r.row.as_str(), &r.kind)).collect();
    assert_eq!(
        kinds,
        vec![
            (
                "codex",
                &InstallKind::SelfUpdating {
                    args: &["update"],
                    codex_home: Some("/home/u/.codex".into())
                }
            ),
            ("agy", &InstallKind::native(&["update"])),
        ]
    );
}
