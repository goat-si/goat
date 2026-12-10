//! Compatibility tests for review hunk RPC frames.
use super::PeerRpcBody;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum OldRpc {
    UiThreadPanel { frame: Value },
}

#[test]
fn old_peer_gets_the_original_shape_and_opt_in_is_explicit() {
    let request = json!({"op":"ui_thread_panel","frame":{"type":"pull_request_timeline","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","pullRequest":{"host":"github.com","repository":"a/b","number":1}}});
    let parsed: PeerRpcBody = serde_json::from_value(request.clone()).unwrap();
    let encoded = serde_json::to_value(parsed).unwrap();
    assert_eq!(encoded, request);
    let OldRpc::UiThreadPanel { frame } =
        serde_json::from_value::<OldRpc>(encoded.clone()).unwrap();
    assert_eq!(frame["type"], "pull_request_timeline");
    let mut opted = encoded;
    opted["includeReviewHunks"] = json!(true);
    assert!(serde_json::from_value::<OldRpc>(opted.clone()).is_err());
    assert!(serde_json::from_value::<PeerRpcBody>(opted).is_ok());
}

#[test]
fn deployment_panel_frames_are_opted_in_and_remain_thread_scoped() {
    assert!(
        crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOTE_PR_DEPLOYMENTS)
    );
    for input in [
        None,
        Some(
            json!({"action":"approve-deployment","headSha":"a".repeat(40),"runId":7,"environmentIds":[4]}),
        ),
        Some(
            json!({"action":"reject-deployment","headSha":"a".repeat(40),"runId":7,"environmentIds":[4]}),
        ),
    ] {
        let mut frame = json!({"type":if input.is_some() { "pull_request_run_action" } else { "pull_request_deployments" },"reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
        if let Some(input) = input {
            frame["input"] = input;
        }
        let request = json!({"op":"ui_thread_panel","frame":frame});
        assert!(serde_json::from_value::<PeerRpcBody>(request.clone()).is_ok());
        let mut escaped = request.clone();
        escaped["frame"]["machine"] = json!({"nodeId":"third","name":"third"});
        assert!(serde_json::from_value::<PeerRpcBody>(escaped).is_err());
        let mut unscoped = request;
        unscoped["frame"]
            .as_object_mut()
            .unwrap()
            .remove("threadId");
        assert!(serde_json::from_value::<PeerRpcBody>(unscoped).is_err());
    }
}
