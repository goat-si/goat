use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

const ID: &str = "0123456789abcdef0123456789abcdef.host0123456789abcdef-1:7";

fn show(name: String, path: String) -> Value {
    json!({"type":"show_permission_guide","id":ID,"budgetMs":1000,"deadlineAtMs":1800000000000u64,"permission":"accessibility","target":{"bundlePath":path,"name":name}})
}

#[test]
fn utf16_bounds_and_schema_residual() {
    let schema =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let accepted = show("😀".repeat(64), format!("/{}.app", "😀".repeat(2045)));
    assert!(serde_json::from_value::<HostFrame>(accepted.clone()).is_ok());
    assert!(schema.is_valid(&accepted));
    for value in [
        show("😀".repeat(65), "/Helper.app".into()),
        show("Helper".into(), format!("/{}.app", "😀".repeat(2046))),
    ] {
        assert!(serde_json::from_value::<HostFrame>(value.clone()).is_err());
        // Schema counts Unicode scalar values; serde enforces the tighter UTF-16 limit.
        assert!(schema.is_valid(&value));
    }
}

#[test]
fn absent_flags_preserve_existing_wire_bytes() {
    #[derive(serde::Serialize)]
    #[serde(
        tag = "type",
        rename_all = "snake_case",
        rename_all_fields = "camelCase"
    )]
    enum OldHostStatus<'a> {
        HostStatus {
            sub_id: &'a String,
            pressure: &'a goat2_contracts::HostPressure,
            disk: &'a goat2_contracts::HostDiskPressure,
            admission: &'a goat2_contracts::HostAdmission,
        },
    }
    let host_text = include_str!("fixtures/host_frame/host_status.json");
    let host: HostFrame = serde_json::from_str(host_text).unwrap();
    let HostFrame::HostStatus {
        sub_id,
        pressure,
        disk,
        admission,
        ..
    } = &host
    else {
        panic!("host_status")
    };
    let old = OldHostStatus::HostStatus {
        sub_id,
        pressure,
        disk,
        admission,
    };
    assert_eq!(
        serde_json::to_string(&host).unwrap(),
        serde_json::to_string(&old).unwrap()
    );
    let attach = format!(
        r#"{{"type":"desktop_screen_attach","reqId":"r1","version":2,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":"{}"}}"#,
        "A".repeat(43)
    );
    let parsed: ClientFrame = serde_json::from_str(&attach).unwrap();
    assert_eq!(serde_json::to_string(&parsed).unwrap(), attach);
}

#[test]
fn grantee_name_uses_utf16_and_is_absent_only() {
    use goat2_contracts::ComputerUsePermissions;
    let mut value: Value = serde_json::from_str(include_str!(
        "fixtures/computer_use_permissions/with_grantee.json"
    ))
    .unwrap();
    value["grantee"]["name"] = json!("😀".repeat(64));
    let parsed: ComputerUsePermissions = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    value["grantee"]["name"] = json!("😀".repeat(65));
    assert!(serde_json::from_value::<ComputerUsePermissions>(value.clone()).is_err());
    let schema = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        ComputerUsePermissions,
    >())
    .unwrap();
    assert!(schema.is_valid(&value)); // JSON Schema counts code points rather than UTF-16 units.
}

#[test]
fn unknown_outcome_counts_unicode_code_points() {
    let value = serde_json::json!({"kind": "é".repeat(33)});
    let schema = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        goat2_contracts::screen_relay::PermissionGuideOutcome,
    >())
    .unwrap();
    assert!(schema.is_valid(&value));
    assert!(
        serde_json::from_value::<goat2_contracts::screen_relay::PermissionGuideOutcome>(value)
            .is_ok()
    );
    let value = serde_json::json!({"kind": "é".repeat(65)});
    assert!(!schema.is_valid(&value));
    assert!(
        serde_json::from_value::<goat2_contracts::screen_relay::PermissionGuideOutcome>(value)
            .is_err()
    );
}
