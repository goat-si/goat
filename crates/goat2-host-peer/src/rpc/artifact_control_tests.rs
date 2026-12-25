//! Tests for artifact control frames.
use super::*;
use serde_json::json;

#[test]
fn artifact_control_is_closed_and_cannot_name_a_machine() {
    let examples = [
        json!({"type":"artifact_list"}),
        json!({"type":"artifact_get","artifactId":"art_00000000000000000000000000000000"}),
        json!({"type":"artifact_read_text","artifactId":"art_00000000000000000000000000000000"}),
        json!({"type":"artifact_create","title":"a","kind":"html","text":"x"}),
        json!({"type":"artifact_promote","threadId":"t","path":"a"}),
        json!({"type":"artifact_restore","artifactId":"art_00000000000000000000000000000000","version":1,"expectedVersion":1}),
        json!({"type":"artifact_delete","artifactId":"art_00000000000000000000000000000000","expectedVersion":1}),
        json!({"type":"artifact_rename","artifactId":"art_00000000000000000000000000000000","title":"new"}),
        json!({"type":"artifact_update","artifactId":"art_00000000000000000000000000000000","expectedVersion":1,"text":"new"}),
        json!({"type":"artifact_set_starred","artifactId":"art_00000000000000000000000000000000","starred":true}),
        json!({"type":"artifact_query","view":"starred","query":"plan","in":"content","kind":"html","purpose":"plan","projectId":"p","threadId":"t","sourceKind":"bot","sort":"title","limit":60,"cursor":"c"}),
        json!({"type":"artifact_facets","view":"all","query":"plan","in":"title","kind":"html","purpose":"plan","projectId":"p","threadId":"t","sourceKind":"thread"}),
        json!({"type":"artifact_previews","versionIds":["artv_00000000000000000000000000000000"]}),
        json!({"type":"artifact_set_archived","artifactId":"art_00000000000000000000000000000000","archived":true}),
        json!({"type":"artifact_set_purpose","artifactId":"art_00000000000000000000000000000000","purpose":null}),
        json!({"type":"artifact_mark_opened","artifactId":"art_00000000000000000000000000000000"}),
        json!({"type":"artifact_save_to_workspace","artifactId":"art_00000000000000000000000000000000","threadId":"t","path":"a"}),
    ];
    for mut frame in examples {
        frame["reqId"] = json!("r");
        frame["clientRequestId"] = json!("c");
        let request = |frame| json!({"reqId":"r","body":{"op":"ui_thread_control","frame":frame}});
        assert!(
            serde_json::from_value::<PeerRpcRequest>(request(frame.clone())).is_ok(),
            "{frame}"
        );
        frame["machine"] = json!({"nodeId":"peer","name":"Peer"});
        assert!(serde_json::from_value::<PeerRpcRequest>(request(frame)).is_err());
    }
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_THREAD_ARTIFACTS));
    assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_ARTIFACT_LIBRARY));
}
