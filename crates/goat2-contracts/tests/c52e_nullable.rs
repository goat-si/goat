use goat2_contracts::{ChatAttachmentInput, ModelSelection};
use ts_rs::TS;

#[test]
fn shared_inputs_accept_null_and_expose_it_in_typescript() {
    let model: ModelSelection =
        serde_json::from_value(serde_json::json!({"instanceId":"p","model":"m","options":null}))
            .unwrap();
    assert!(model.options.is_none());
    let attachment: ChatAttachmentInput = serde_json::from_value(serde_json::json!({"type":"image","id":"i","name":"n","mimeType":"image/png","sizeBytes":1,"blob":null})).unwrap();
    assert!(attachment.blob.is_none());
    assert!(ChatAttachmentInput::decl(&ts_rs::Config::new()).contains("blob?: BlobRef | null"));
    assert!(
        ModelSelection::decl(&ts_rs::Config::new())
            .contains("options?: Array<ProviderOptionSelection> | null")
    );
    assert!(ChatAttachmentInput::decl(&ts_rs::Config::new()).contains("blob?: BlobRef | null"));
}
