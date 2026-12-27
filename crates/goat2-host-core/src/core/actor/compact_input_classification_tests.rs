use super::*;
use goat2_engine_api::EngineInputKind;

fn queued() -> QueuedInput {
    QueuedInput {
        input_id: InputId::new("compact"),
        text: "/compact".into(),
        mode: InputMode::Followup,
        source: InputSource::User,
        attachments: vec![],
        context_records: vec![],
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        model_override: None,
        quoted_message: None,
    }
}
fn engine(q: &QueuedInput) -> crate::engine::EngineInput {
    crate::engine::EngineInput {
        kind: EngineInputKind::Prompt,
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        input_id: q.input_id.clone(),
        text: q.text.clone(),
        attachments: q.attachments.clone(),
    }
}
#[test]
fn classifies_raw_queued_input_before_rendering_for_both_drivers() {
    for driver in [
        goat2_contracts::EngineDriver::Codex,
        goat2_contracts::EngineDriver::Pi,
        goat2_contracts::EngineDriver::Omo,
    ] {
        let plain = queued();
        let mut context = queued();
        context
            .context_records
            .push(goat2_contracts::ComposerContextRecord::App {
                mention_id: "m".into(),
                app_bundle_id: "test.app".into(),
                name: None,
            });
        let mut attachment = queued();
        attachment
            .attachments
            .push(goat2_contracts::ChatAttachment {
                kind: goat2_contracts::ChatAttachmentType::Image,
                id: "a".into(),
                name: "a.png".into(),
                mime_type: "image/png".into(),
                size_bytes: 3,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
            });
        let batch = [plain, context, attachment];
        let mut inputs: Vec<_> = batch.iter().map(engine).collect();
        classify_engine_inputs(&driver, &batch, &mut inputs);
        assert!(matches!(inputs[0].kind, EngineInputKind::Compact { .. }));
        assert_eq!(inputs[1].kind, EngineInputKind::Prompt);
        assert_eq!(inputs[2].kind, EngineInputKind::Prompt);
        inputs[1].text.push_str("\n\nrendered context");
        assert_eq!(inputs[1].kind, EngineInputKind::Prompt);
        assert!(is_native_compaction(&driver, &batch[..1], false));
        assert!(!is_native_compaction(&driver, &batch[..1], true));
        assert!(!is_native_compaction(&driver, &batch[1..2], false));
        assert!(!is_native_compaction(&driver, &batch[2..3], false));
    }
}

#[test]
fn leading_space_is_native_for_pi_and_omo_but_literal_for_codex() {
    let mut input = queued();
    input.text = "  /compact keep details".into();
    for driver in [
        goat2_contracts::EngineDriver::Pi,
        goat2_contracts::EngineDriver::Omo,
    ] {
        assert!(is_native_compaction(
            &driver,
            std::slice::from_ref(&input),
            false
        ));
    }
    assert!(!is_native_compaction(
        &goat2_contracts::EngineDriver::Codex,
        &[input],
        false
    ));
}
