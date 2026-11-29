use goat2_contracts::WorktreesDirectoryStatus;
use serde_json::json;

#[test]
fn directory_status_roundtrips_future_reasons_and_requires_nullable_fields() {
    let value = json!({"configured":"/custom","directory":"/fallback", "unavailable":{"reason":"future-reason","path":null}});
    let status: WorktreesDirectoryStatus = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(status).unwrap(), value);
    assert!(
        serde_json::from_value::<WorktreesDirectoryStatus>(
            json!({"configured":"x","directory":"y"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<WorktreesDirectoryStatus>(
            json!({"configured":"x","directory":"y","unavailable":{"reason":"invalid"}})
        )
        .is_err()
    );
}
