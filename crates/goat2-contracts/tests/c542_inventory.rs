use goat2_contracts::{ProviderProbeResult, ServerProviderSkill};
use serde_json::json;

#[test]
fn old_provider_entry_keeps_its_exact_wire_encoding() {
    let old = include_str!("fixtures/c542_old_entry_compact.txt");
    let entry: goat2_contracts::ServerProviderEntry = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&entry).unwrap(), old);
}

#[test]
fn old_probe_keeps_its_exact_wire_encoding() {
    let old = include_str!("fixtures/c542_old_probe_compact.txt");
    let probe: ProviderProbeResult = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_string(&probe).unwrap(), old);
}

#[test]
fn inventory_truncated_is_absent_only_true() {
    let old = include_str!("fixtures/c542_old_entry_compact.txt");
    let mut value: serde_json::Value = serde_json::from_str(old).unwrap();
    let schema = goat2_contracts::codegen::schema_value::<goat2_contracts::ServerProviderEntry>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    value["inventoryTruncated"] = json!(true);
    assert!(validator.is_valid(&value));
    let entry: goat2_contracts::ServerProviderEntry =
        serde_json::from_value(value.clone()).unwrap();
    assert!(entry.inventory_truncated);
    assert_eq!(
        serde_json::to_value(entry).unwrap()["inventoryTruncated"],
        true
    );
    for invalid in [json!(false), json!(null)] {
        value["inventoryTruncated"] = invalid;
        assert!(!validator.is_valid(&value));
        assert!(
            serde_json::from_value::<goat2_contracts::ServerProviderEntry>(value.clone()).is_err()
        );
    }
}

#[test]
fn inventory_at_budget_fits_a_representative_providers_envelope() {
    use goat2_contracts::{
        HostFrame, ServerProviderEntry, ServerProviderWorkspaceSnapshot, limits,
    };
    let mut entry: ServerProviderEntry =
        serde_json::from_str(include_str!("fixtures/c542_old_entry_compact.txt")).unwrap();
    let skill: ServerProviderSkill =
        serde_json::from_value(json!({"name":"s", "path":"x".repeat(4096), "enabled":true}))
            .unwrap();
    let row = ServerProviderWorkspaceSnapshot {
        cwd: "/work".into(),
        checked_at: "2026-11-29T00:00:00Z".into(),
        slash_commands: vec![],
        slash_commands_pending: None,
        skills: vec![skill; 500],
        option_descriptors: None,
        models: None,
        removed_models: None,
        models_pending: None,
    };
    let mut snapshots = vec![row.clone(), row.clone()];
    let mut last = row;
    let one = last.skills[0].clone();
    last.skills.clear();
    snapshots.push(last);
    // Binary-search the last row, measuring JSON field names and punctuation as well.
    let (mut low, mut high) = (0_usize, 500_usize);
    while low < high {
        let mid = (low + high).div_ceil(2);
        snapshots.last_mut().unwrap().skills = vec![one.clone(); mid];
        let bytes = serde_json::to_vec(&json!({"workspaceSnapshots":snapshots}))
            .unwrap()
            .len();
        if bytes <= limits::PROVIDERS_INVENTORY_MAX_BYTES {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    snapshots.last_mut().unwrap().skills = vec![one; low];
    let bytes = serde_json::to_vec(&json!({"workspaceSnapshots":snapshots}))
        .unwrap()
        .len();
    assert!(bytes <= limits::PROVIDERS_INVENTORY_MAX_BYTES);
    assert!(bytes > limits::PROVIDERS_INVENTORY_MAX_BYTES - 8192);
    entry.workspace_snapshots = Some(snapshots);
    entry.inventory_truncated = true;
    let frame = HostFrame::Providers {
        sub_id: "s".into(),
        providers: vec![entry],
        provider_handoff: false,
    };
    assert!(serde_json::to_vec(&frame).unwrap().len() < limits::HOST_FRAME_MAX_BYTES);
}

#[test]
fn inventory_validation_and_compatibility() {
    let old = include_str!("fixtures/provider_probe_result/registry_signin.json");
    let decoded: ProviderProbeResult = serde_json::from_str(old).unwrap();
    let original: serde_json::Value = serde_json::from_str(old).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), original);
    let skill = json!({"name":"  review  ","path":" /skill ","enabled":true,"unknown":1});
    let parsed: ServerProviderSkill = serde_json::from_value(skill).unwrap();
    assert_eq!(parsed.name, "review");
    assert_eq!(parsed.path, "/skill");
    assert!(
        serde_json::to_value(&parsed)
            .unwrap()
            .get("unknown")
            .is_none()
    );
    let mut bad = parsed.clone();
    bad.name = " ".into();
    assert!(serde_json::to_value(&bad).is_err());
    bad.name = "😀".repeat(129);
    assert!(serde_json::to_value(&bad).is_err());
    assert!(
        serde_json::from_value::<ServerProviderSkill>(
            json!({"name":"😀".repeat(129),"path":"/s","enabled":true})
        )
        .is_err()
    );
    let mut probe: ProviderProbeResult = serde_json::from_value(original).unwrap();
    probe.skills = Some(vec![parsed; 501]);
    assert!(serde_json::to_string(&probe).is_err());
}

#[test]
fn inventory_string_boundaries_are_checked_on_read_and_write() {
    let base = json!({"name":"n", "path":"/p", "enabled":true});
    for (field, limit) in [
        ("name", 256),
        ("scope", 256),
        ("displayName", 256),
        ("description", 1024),
        ("shortDescription", 1024),
        ("path", 4096),
    ] {
        let mut value = base.clone();
        value[field] = json!("x".repeat(limit));
        let skill: ServerProviderSkill = serde_json::from_value(value.clone()).unwrap();
        assert!(serde_json::to_string(&skill).is_ok(), "{field}");
        value[field] = json!("x".repeat(limit + 1));
        assert!(
            serde_json::from_value::<ServerProviderSkill>(value).is_err(),
            "{field}"
        );
        let mut invalid = skill;
        match field {
            "name" => invalid.name.push('x'),
            "path" => invalid.path.push('x'),
            "scope" => invalid.scope.as_mut().unwrap().push('x'),
            "displayName" => invalid.display_name.as_mut().unwrap().push('x'),
            "description" => invalid.description.as_mut().unwrap().push('x'),
            "shortDescription" => invalid.short_description.as_mut().unwrap().push('x'),
            _ => unreachable!(),
        }
        assert!(serde_json::to_string(&invalid).is_err(), "{field}");
    }
    for (field, limit) in [("name", 256), ("description", 1024)] {
        let mut command = json!({"name":"n"});
        command[field] = json!("x".repeat(limit));
        assert!(
            serde_json::from_value::<goat2_contracts::ServerProviderSlashCommand>(command.clone())
                .is_ok()
        );
        command[field] = json!("x".repeat(limit + 1));
        assert!(
            serde_json::from_value::<goat2_contracts::ServerProviderSlashCommand>(command).is_err()
        );
    }
    for (count, valid) in [(1024, true), (1025, false)] {
        let input = json!({"name":"n", "input":{"hint":"x".repeat(count)}});
        assert_eq!(
            serde_json::from_value::<goat2_contracts::ServerProviderSlashCommand>(input).is_ok(),
            valid
        );
    }
    for (count, valid) in [(4096, true), (4097, false)] {
        let snapshot = json!({"cwd":"x".repeat(count), "checkedAt":"2026-11-29T00:00:00Z", "slashCommands":[], "skills":[]});
        assert_eq!(
            serde_json::from_value::<goat2_contracts::ServerProviderWorkspaceSnapshot>(snapshot)
                .is_ok(),
            valid
        );
    }
}

#[test]
fn inventory_list_boundaries_are_checked_on_read_and_write() {
    let skill = json!({"name":"s", "path":"/p", "enabled":true});
    let command = json!({"name":"c"});
    let snapshot =
        json!({"cwd":"/w", "checkedAt":"2026-11-29T00:00:00Z", "slashCommands":[], "skills":[]});
    let base: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/provider_probe_result/registry_signin.json"
    ))
    .unwrap();
    for (field, limit, item) in [
        ("skills", 500, skill),
        ("slashCommands", 500, command),
        ("workspaceSnapshots", 32, snapshot),
    ] {
        let mut value = base.clone();
        value[field] = json!(vec![item.clone(); limit]);
        let probe: ProviderProbeResult = serde_json::from_value(value.clone()).unwrap();
        assert!(serde_json::to_string(&probe).is_ok());
        value[field] = json!(vec![item; limit + 1]);
        assert!(serde_json::from_value::<ProviderProbeResult>(value).is_err());
        let mut bad = probe;
        match field {
            "skills" => {
                let list = bad.skills.as_mut().unwrap();
                list.push(list[0].clone());
            }
            "slashCommands" => {
                let list = bad.slash_commands.as_mut().unwrap();
                list.push(list[0].clone());
            }
            "workspaceSnapshots" => {
                let list = bad.workspace_snapshots.as_mut().unwrap();
                list.push(list[0].clone());
            }
            _ => unreachable!(),
        }
        assert!(serde_json::to_string(&bad).is_err());
    }
}
