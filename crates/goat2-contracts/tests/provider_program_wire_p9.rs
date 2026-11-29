use goat2_contracts::{
    ProviderProgram, ServerProviderCompatibilityAdvisory, ServerProviderUpdateState,
    ServerProviderVersionAdvisory,
};
use serde_json::{Value, json};

fn program() -> Value {
    json!({"path":"/bin/codex", "source":"path", "others":[]})
}

#[test]
fn program_roundtrips_future_values_and_rejects_null_optional_fields() {
    let mut v = program();
    v["source"] = json!("futureSource");
    let decoded: ProviderProgram = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), v);
    for field in ["realPath", "version", "install"] {
        let mut v = program();
        v[field] = Value::Null;
        assert!(
            serde_json::from_value::<ProviderProgram>(v).is_err(),
            "{field}"
        );
    }
}

#[test]
fn program_bounds_use_utf16_and_check_serialization() {
    for (field, limit) in [("path", 4096), ("version", 128)] {
        let mut v = program();
        v[field] = json!("😀".repeat(limit / 2));
        let mut decoded: ProviderProgram = serde_json::from_value(v.clone()).unwrap();
        v[field] = json!("😀".repeat(limit / 2 + 1));
        assert!(serde_json::from_value::<ProviderProgram>(v).is_err());
        if field == "path" {
            decoded.path = "😀".repeat(limit / 2 + 1);
        } else {
            decoded.version = Some("😀".repeat(limit / 2 + 1));
        }
        assert!(serde_json::to_value(decoded).is_err());
    }
    let mut v = program();
    v["others"] = json!(vec![json!({"path":"x", "origin":"path"}); 17]);
    assert!(serde_json::from_value::<ProviderProgram>(v).is_err());
}

#[test]
fn v1_advisory_nullability_defaults_and_output_bound() {
    let v = json!({"status":"future", "currentVersion":null,"latestVersion":null,"updateCommand":null,"checkedAt":null,"message":null});
    let advisory: ServerProviderVersionAdvisory = serde_json::from_value(v.clone()).unwrap();
    assert!(!advisory.can_update);
    let mut missing = v.clone();
    missing.as_object_mut().unwrap().remove("message");
    assert!(serde_json::from_value::<ServerProviderVersionAdvisory>(missing).is_err());
    let mut null_optional = v;
    null_optional["canInstallVersion"] = Value::Null;
    assert!(serde_json::from_value::<ServerProviderVersionAdvisory>(null_optional).is_err());
    assert!(serde_json::from_value::<ServerProviderCompatibilityAdvisory>(json!({"status":"unknown","message":null,"recommendedVersion":null,"recommendedRange":null})).is_ok());
    let mut update = json!({"status":"running","startedAt":null,"finishedAt":null,"message":null,"output":"😀".repeat(5000)});
    assert!(serde_json::from_value::<ServerProviderUpdateState>(update.clone()).is_ok());
    update["output"] = json!("😀".repeat(5001));
    assert!(serde_json::from_value::<ServerProviderUpdateState>(update).is_err());
}

#[test]
fn running_program_version_is_absent_only_and_counts_are_u32() {
    use goat2_contracts::ServerProviderRunningProgram;
    let v = json!({"path":"/bin/codex","threads":u32::MAX,"idleThreads":0,"current":true});
    let decoded: ServerProviderRunningProgram = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), v);
    let mut null_version = v.clone();
    null_version["version"] = Value::Null;
    assert!(serde_json::from_value::<ServerProviderRunningProgram>(null_version).is_err());
    for field in ["threads", "idleThreads"] {
        let mut too_large = v.clone();
        too_large[field] = json!(u64::from(u32::MAX) + 1);
        assert!(serde_json::from_value::<ServerProviderRunningProgram>(too_large).is_err());
    }
}

#[test]
fn approved_install_tools_are_known_and_roundtrip() {
    use goat2_contracts::ProviderProgramInstallTool;
    for literal in [
        "vitePlus",
        "npm",
        "pnpm",
        "bun",
        "yarn",
        "volta",
        "homebrew",
        "homebrewCask",
        "codexStandalone",
        "claudeNative",
        "opencodeNative",
        "macports",
        "nix",
        "mise",
        "unknown",
    ] {
        let tool: ProviderProgramInstallTool = serde_json::from_value(json!(literal)).unwrap();
        assert!(tool.is_known(), "{literal}");
        assert_eq!(serde_json::to_value(tool).unwrap(), json!(literal));
    }
    for literal in ["homebrewFormula", "openCodeNative", "manual"] {
        let tool: ProviderProgramInstallTool = serde_json::from_value(json!(literal)).unwrap();
        assert!(!tool.is_known(), "{literal}");
    }
}

#[test]
fn advisory_strings_trim_ecmascript_whitespace_before_validation() {
    let v = json!({"status":"current", "currentVersion":"\u{feff}1.2\u{a0}", "latestVersion":" 2 ", "updateCommand":"\tupdate \n", "checkedAt":null, "message":"\u{3000}ready\u{feff}"});
    let advisory: ServerProviderVersionAdvisory = serde_json::from_value(v).unwrap();
    assert_eq!(advisory.current_version.as_deref(), Some("1.2"));
    assert_eq!(advisory.latest_version.as_deref(), Some("2"));
    assert_eq!(advisory.update_command.as_deref(), Some("update"));
    assert_eq!(advisory.message.as_deref(), Some("ready"));
    let mut empty = serde_json::to_value(&advisory).unwrap();
    empty["message"] = json!("\u{feff}\u{a0}");
    assert!(serde_json::from_value::<ServerProviderVersionAdvisory>(empty).is_err());
    let compat: ServerProviderCompatibilityAdvisory = serde_json::from_value(json!({"status":"supported", "message":" ok ", "recommendedVersion":" 1 ", "recommendedRange":" >=1 "})).unwrap();
    assert_eq!(compat.recommended_range.as_deref(), Some(">=1"));
}

#[test]
fn update_output_is_trimmed_before_utf16_limit_and_paths_keep_spaces() {
    let mut v = json!({"status":"running", "startedAt":null, "finishedAt":null, "message":null, "output":format!(" \u{feff}{}\u{a0} ", "😀".repeat(5000))});
    let state: ServerProviderUpdateState = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(state.output.as_deref(), Some("😀".repeat(5000).as_str()));
    v["output"] = json!(format!(" {} ", "😀".repeat(5001)));
    assert!(serde_json::from_value::<ServerProviderUpdateState>(v).is_err());
    let mut p = program();
    p["path"] = json!(" /bin/codex ");
    p["realPath"] = json!(" /real/codex ");
    let decoded: ProviderProgram = serde_json::from_value(p.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), p);
}

#[test]
fn advisory_timestamps_enforce_utf16_limit_in_both_directions() {
    let at_limit = format!("2026-11-29T12:00:00.{}Z", "1".repeat(107));
    let over_limit = format!("2026-11-29T12:00:00.{}Z", "1".repeat(108));
    assert_eq!(at_limit.encode_utf16().count(), 128);
    let base = json!({"status":"running", "startedAt":null, "finishedAt":null, "message":null, "output":null});
    for field in ["startedAt", "finishedAt"] {
        let mut v = base.clone();
        v[field] = json!(at_limit);
        let mut decoded: ServerProviderUpdateState = serde_json::from_value(v.clone()).unwrap();
        assert!(serde_json::to_value(&decoded).is_ok());
        v[field] = json!(over_limit);
        assert!(serde_json::from_value::<ServerProviderUpdateState>(v).is_err());
        if field == "startedAt" {
            decoded.started_at = Some(over_limit.clone());
        } else {
            decoded.finished_at = Some(over_limit.clone());
        }
        assert!(serde_json::to_value(decoded).is_err());
    }
    let mut v = json!({"status":"current", "currentVersion":null, "latestVersion":null, "updateCommand":null, "checkedAt":at_limit, "message":null});
    let mut advisory: ServerProviderVersionAdvisory = serde_json::from_value(v.clone()).unwrap();
    v["checkedAt"] = json!(over_limit);
    assert!(serde_json::from_value::<ServerProviderVersionAdvisory>(v).is_err());
    advisory.checked_at = Some(over_limit);
    assert!(serde_json::to_value(advisory).is_err());
}
