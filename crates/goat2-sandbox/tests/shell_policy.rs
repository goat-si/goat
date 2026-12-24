//! The launcher applies a policy's shell rules before anything starts.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use serde_json::{Value, json};

#[path = "support/launcher.rs"]
mod launcher;
use launcher::{base_policy, run, text};

fn policy() -> Value {
    let mut policy = base_policy(json!({"mode": "deny"}));
    policy["shell"] = json!({"rules": [
        {"program": "printf", "decision": "deny", "reason": "no printf here"},
        {"program": "id", "decision": "ask", "reason": "id asks"},
    ]});
    policy
}

#[test]
fn the_launcher_refuses_what_the_rules_deny_or_ask_about() {
    for (args, reason) in [
        (vec!["/usr/bin/printf", "x"], "is denied: no printf here"),
        (
            vec!["/bin/sh", "-c", "echo a; printf x"],
            "is denied: no printf here",
        ),
        (
            vec!["/bin/sh", "-c", "echo $(printf x)"],
            "is denied: no printf here",
        ),
        (
            vec!["/usr/bin/env", "printf", "x"],
            "is denied: no printf here",
        ),
        (vec!["/usr/bin/id"], "needs a person's approval: id asks"),
        (vec!["id"], "needs a person's approval: id asks"),
        (vec!["/bin/sh", "-c", "$x"], "needs a person's approval"),
    ] {
        let mut all = vec!["--"];
        all.extend(&args);
        let out = run(&policy(), &all);
        assert_eq!(out.status.code(), Some(1), "{args:?} {out:?}");
        assert!(out.stdout.is_empty(), "{args:?} {out:?}");
        assert!(text(&out.stderr).contains(reason), "{args:?} {out:?}");
    }
}

#[test]
fn other_commands_run_and_a_loosening_rule_does_not_load() {
    let out = run(&policy(), &["--", "/bin/sh", "-c", "echo fine"]);
    assert_eq!(text(&out.stdout), "fine", "{out:?}");
    let mut loose = policy();
    loose["shell"]["rules"][0]["decision"] = json!("allow");
    let out = run(&loose, &["--", "/bin/sh", "-c", "echo fine"]);
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
}
