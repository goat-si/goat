use super::process::wait_for_stall;
use super::*;
use std::collections::HashMap;
use std::ffi::OsString;

#[test]
fn build_clone_env_scrubs_selectors_and_host_vars_and_sets_non_interactive() {
    let inherited = vec![
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/Users/dev"),
        ("GIT_SSH_COMMAND", "ssh -i /tmp/key"),
        ("GIT_SSL_CAINFO", "/etc/ssl/ca.pem"),
        ("GIT_DIR", "/wrong/.git"),
        ("git_work_tree", "/wrong"),
        ("GIT_COMMON_DIR", "/wrong/.git"),
        ("GIT_INDEX_FILE", "/wrong/index"),
        ("GIT_OBJECT_DIRECTORY", "/wrong/objects"),
        ("GIT_QUARANTINE_PATH", "/wrong/quarantine"),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", "/wrong/alt"),
        ("GOAT2_HOST_TOKEN", "secret-host-token"),
        ("GOAT2_DATA_DIR", "/tmp/goat2-data"),
        ("goat2_passkey_bridge_token", "secret-passkey"),
        ("GOAT2_CUSTOM_INTERNAL", "secret-custom"),
        ("ELECTRON_RUN_AS_NODE", "1"),
        ("GCM_INTERACTIVE", "always"),
        ("GIT_ASKPASS", "/usr/bin/askpass"),
        ("SSH_ASKPASS", "/usr/bin/ssh-askpass"),
        ("SSH_ASKPASS_REQUIRE", "force"),
        ("GIT_TERMINAL_PROMPT", "1"),
    ]
    .into_iter()
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));

    let built = build_clone_env(inherited);
    let map: HashMap<String, String> = built
        .iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();

    // No duplicate keys for overridden non-interactive variables.
    assert_eq!(
        built.len(),
        map.len(),
        "clone env must not contain duplicate keys"
    );

    // Preserved user environment (zero UX friction).
    assert_eq!(map.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
    assert_eq!(map.get("HOME").map(String::as_str), Some("/Users/dev"));
    assert_eq!(
        map.get("GIT_SSH_COMMAND").map(String::as_str),
        Some("ssh -i /tmp/key")
    );
    assert_eq!(
        map.get("GIT_SSL_CAINFO").map(String::as_str),
        Some("/etc/ssl/ca.pem")
    );

    // Scrubbed Git repository selectors and GOAT2/Electron host runtime vars.
    for scrubbed in [
        "GIT_DIR",
        "git_work_tree",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_QUARANTINE_PATH",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GOAT2_HOST_TOKEN",
        "GOAT2_DATA_DIR",
        "goat2_passkey_bridge_token",
        "GOAT2_CUSTOM_INTERNAL",
        "ELECTRON_RUN_AS_NODE",
    ] {
        assert!(
            !map.contains_key(scrubbed),
            "{scrubbed} must be scrubbed from clone environment"
        );
    }

    // Enforced non-interactive variables.
    assert_eq!(
        map.get("GCM_INTERACTIVE").map(String::as_str),
        Some("never")
    );
    assert_eq!(map.get("GIT_ASKPASS").map(String::as_str), Some(""));
    assert_eq!(map.get("GIT_PROGRESS_DELAY").map(String::as_str), Some("0"));
    assert_eq!(
        map.get("GIT_TERMINAL_PROMPT").map(String::as_str),
        Some("0")
    );
    assert_eq!(map.get("LANGUAGE").map(String::as_str), Some("C"));
    assert_eq!(map.get("SSH_ASKPASS").map(String::as_str), Some(""));
    assert_eq!(
        map.get("SSH_ASKPASS_REQUIRE").map(String::as_str),
        Some("never")
    );
    assert_eq!(
        CloneOptions::default().stall_timeout,
        Some(DEFAULT_CLONE_STALL_TIMEOUT)
    );
}

#[tokio::test]
async fn wait_for_stall_resets_on_activity_and_fires_on_silence_or_eof() {
    let limit = Duration::from_millis(200);
    let (tx, rx) = tokio::sync::watch::channel(0u64);
    let task = tokio::spawn(wait_for_stall(limit, rx, None));

    // Four activity ticks spaced 75ms apart (300ms total > 200ms limit) must keep resetting the timer.
    for _ in 0..4 {
        // discipline-allow: test-fixed-sleep paces activity ticks against the stall timer; nothing is read back after it
        tokio::time::sleep(Duration::from_millis(75)).await;
        assert!(
            !task.is_finished(),
            "stall timer must not fire while activity ticks arrive"
        );
        tx.send_modify(|n| *n += 1);
    }

    // Dropping stderr sender (EOF) must still let the stall timer fire after `limit`.
    drop(tx);
    let elapsed_limit = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("stall timer must fire after EOF")
        .unwrap();
    assert_eq!(elapsed_limit, limit);
}
