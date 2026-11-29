use goat2_contracts::ThreadStartMcpInput;
use goat2_host::api::ThreadStartArgs;
use serde_json::{Value, json};

#[test]
fn mcp_start_contract_matches_host_and_preserves_machine() {
    let cases = [
        json!({"task":"work"}),
        json!({"task":"work","title":null,"cwd":null,"model":null,"mode":null,"timeoutMs":null,"clientRequestId":null}),
        json!({"task":"work","title":"title","cwd":"/tmp","model":"model","mode":"wait","timeoutMs":4000,"clientRequestId":"id"}),
    ];
    for input in cases {
        let host: ThreadStartArgs = serde_json::from_value(input.clone()).unwrap();
        let contract: ThreadStartMcpInput = serde_json::from_value(input).unwrap();
        let mut contract_value = serde_json::to_value(contract).unwrap();
        let host_value = serde_json::to_value(host).unwrap();
        for (key, value) in host_value.as_object().unwrap() {
            assert_eq!(
                contract_value.get(key).unwrap_or(&Value::Null),
                value,
                "{key}"
            );
        }
        contract_value["machine"] = json!({"nodeId":"remote","name":"Remote"});
        let remote: ThreadStartMcpInput = serde_json::from_value(contract_value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(remote).unwrap()["machine"],
            contract_value["machine"]
        );
    }
    let extra = json!({"task":"work","unknown":"secret"});
    assert!(serde_json::from_value::<ThreadStartArgs>(extra.clone()).is_err());
    assert!(serde_json::from_value::<ThreadStartMcpInput>(extra).is_err());
}
