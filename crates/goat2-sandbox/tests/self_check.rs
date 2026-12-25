//! goat2-sandbox-exec --self-check: the launcher puts the sandbox around itself and tries to get out.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use serde_json::{Value, json};

#[path = "support/launcher.rs"]
mod launcher;
use launcher::{base_policy, run, text};
#[cfg(target_os = "linux")]
#[path = "support/userns.rs"]
mod userns;

fn report(policy: &Value, extra: &[&str]) -> Option<Value> {
    let mut args = vec!["--self-check"];
    args.extend(extra);
    let out = run(policy, &args);
    #[cfg(target_os = "linux")]
    if policy["network"]["mode"] != "deny" && !userns::namespaces_work() {
        assert!(!out.status.success(), "{out:?}");
        assert!(
            text(&out.stderr).contains("linux_network_namespace"),
            "{out:?}"
        );
        return None;
    }
    assert!(out.status.success(), "{out:?}");
    Some(serde_json::from_str(&text(&out.stdout)).unwrap_or_else(|e| panic!("{e}: {out:?}")))
}

#[test]
fn every_mode_confines_descriptors_network_and_shared_memory() {
    for network in [
        json!({"mode": "deny"}),
        json!({"mode": "loopback_only", "allow_local_ports": [3000]}),
        json!({"mode": "allowlist", "hosts": ["listed.invalid"], "ports": [443]}),
        // Every local port is open here, which Linux refuses.
        #[cfg(target_os = "macos")]
        json!({"mode": "loopback_only"}),
    ] {
        let Some(report) = report(&base_policy(network.clone()), &[]) else {
            continue;
        };
        assert_eq!(report["ok"], true, "{network} {report}");
        for check in ["descriptors", "network", "shared_memory"] {
            assert_eq!(report["checks"][check], "pass", "{network} {report}");
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn bubblewrap_confines_the_same_things() {
    let installed = goat2_sandbox::TRUSTED_BWRAP_PATHS
        .iter()
        .any(|path| std::path::Path::new(path).is_file());
    if !installed || !userns::namespaces_work() {
        assert!(
            std::env::var_os("GOAT2_REQUIRE_BWRAP").is_none(),
            "Bubblewrap cannot be used here"
        );
        return;
    }
    for network in [
        json!({"mode": "deny"}),
        json!({"mode": "allowlist", "hosts": ["listed.invalid"], "ports": [443]}),
    ] {
        let report = report(&base_policy(network.clone()), &["--use-bwrap"]).unwrap();
        assert_eq!(report["ok"], true, "{network} {report}");
    }
}

#[test]
fn a_self_check_takes_no_program() {
    let out = run(
        &base_policy(json!({"mode": "deny"})),
        &["--self-check", "--", "/bin/true"],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn system_v_shared_memory_is_refused() {
    let script = "print defined(shmget(0, 4096, 01600)) ? 'made' : 'refused'";
    let out = run(
        &base_policy(json!({"mode": "deny"})),
        &["--", "/usr/bin/perl", "-e", script],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(text(&out.stdout), "refused", "{out:?}");
}
