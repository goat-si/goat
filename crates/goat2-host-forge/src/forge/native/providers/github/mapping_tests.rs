use super::*;
use serde_json::json;

#[test]
fn detail_maps_only_closed_fields_and_rejects_unsafe_check_urls() {
    let key = Key {
        host: "github.com",
        repository: "acme/web",
        number: 7,
    };
    let value = json!({"number":7,"url":"https://github.com/acme/web/pull/7","state":"open", "title":"T", "headBranch":"f", "baseBranch":"main", "updatedAt":"now", "body":"B", "reviewers":[{"login":"alice","name":null,"avatarUrl":null,"extra":"hidden"}], "checks":[{"name":"check","status":"failure","description":null,"url":"javascript:alert(1)","required":true,"extra":"hidden"}], "mergeCapabilities":{"merge":true,"squash":false,"rebase":true,"extra":true},"extra":"hidden"});
    let result = to_detail(&key, &value, "then").unwrap();
    assert_eq!(
        result["checks"],
        json!([{"name":"check","status":"failure","description":null,"url":null,"required":true}])
    );
    assert_eq!(
        result["reviewers"],
        json!([{"login":"alice","name":null,"avatarUrl":null}])
    );
    assert_eq!(
        result["mergeCapabilities"],
        json!({"merge":true,"squash":false,"rebase":true})
    );
}
