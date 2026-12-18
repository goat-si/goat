use crate::composer::{
    ComposerAttachmentManifest, ComposerDraftKey, ComposerError, ComposerInteractionMode,
    ComposerModelSelection, ComposerStore, ComposerTriggerKind, MAX_DRAFT_TEXT_BYTES,
    MentionPrefix, ReasoningEffort, extract_trigger, rebase_ios_container_attachment_path,
    replace_trigger_token,
};

fn valid_sha256() -> String {
    "a".repeat(64)
}

fn sample_attachment(id: &str, path: &str, size: u64) -> ComposerAttachmentManifest {
    ComposerAttachmentManifest {
        attachment_id: id.into(),
        file_path: path.into(),
        file_name: "photo.png".into(),
        mime_type: "image/png".into(),
        byte_size: size,
        sha256_hex: valid_sha256(),
        staged_at_ms: 1_000,
    }
}

#[test]
fn draft_lifecycle_attachments_model_selection_and_safe_send_validation() {
    let mut store = ComposerStore::new();
    let key = ComposerDraftKey::new("env-1", "thr-1");

    // Empty draft rejected.
    assert!(matches!(
        store.validate_for_send(&key, 1_000),
        Err(ComposerError::InvalidDraft { .. })
    ));

    // Whitespace-only draft rejected when no attachments exist.
    store
        .set_draft_text(key.clone(), "   \n\t  ".into(), 1_000)
        .unwrap();
    assert!(matches!(
        store.validate_for_send(&key, 1_100),
        Err(ComposerError::InvalidDraft { .. })
    ));

    // Adding a valid manifest allows attachment-only send.
    let att = sample_attachment(
        "att-1",
        "file:///var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/22222222-2222-4222-8222-222222222222-photo.png",
        4_096,
    );
    store.add_attachment(key.clone(), att, 1_200).unwrap();

    // Configure model/effort/mode.
    store
        .set_model_selection(
            key.clone(),
            ComposerModelSelection {
                provider_instance_id: "codex".into(),
                model_id: "gpt-6.3-astra".into(),
                reasoning_effort: Some(ReasoningEffort::High),
                interaction_mode: ComposerInteractionMode::Plan,
            },
            1_300,
        )
        .unwrap();

    let payload = store.validate_for_send(&key, 1_400).unwrap();
    assert_eq!(payload.text, "");
    assert_eq!(payload.attachments.len(), 1);
    assert_eq!(payload.total_attachment_bytes, 4_096);
    assert_eq!(
        payload.model_selection.as_ref().unwrap().reasoning_effort,
        Some(ReasoningEffort::High)
    );

    // Clear draft while preserving model selection.
    assert!(store.clear_draft(&key, true, 1_500));
    let cleared = store.get_draft(&key).unwrap();
    assert!(cleared.draft.text.is_empty());
    assert!(cleared.attachments.is_empty());
    assert!(cleared.model_selection.is_some());

    // Oversized text rejected cleanly.
    let too_big = "x".repeat(MAX_DRAFT_TEXT_BYTES + 1);
    assert!(matches!(
        store.set_draft_text(key, too_big, 1_600),
        Err(ComposerError::InvalidDraft { .. })
    ));
}

#[test]
fn attachment_security_rejects_traversal_bad_digest_and_rebases_ios_container_uuid() {
    let mut store = ComposerStore::new();
    let key = ComposerDraftKey::new("env-1", "thr-1");

    // Parent-segment path rejected.
    let parent_seg = sample_attachment("att-bad", "/documents/../sibling/notes.txt", 10);
    assert!(matches!(
        store.add_attachment(key.clone(), parent_seg, 1_000),
        Err(ComposerError::InvalidAttachmentPath { .. })
    ));

    // Bad digest rejected.
    let mut bad_digest =
        sample_attachment("att-sha", "/documents/t3-composer-attachments/a.png", 10);
    bad_digest.sha256_hex = "not-hex".into();
    assert!(matches!(
        store.add_attachment(key, bad_digest, 1_000),
        Err(ComposerError::InvalidDraft { .. })
    ));

    // iOS container UUID rotation rebase succeeds for generated UUID filenames.
    let old_uri = "file:///private/var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/33333333-3333-4333-8333-333333333333-clip.png";
    let new_docs = "file:///var/mobile/Containers/Data/Application/99999999-9999-4999-8999-999999999999/Documents";
    let rebased = rebase_ios_container_attachment_path(old_uri, new_docs).unwrap();
    assert_eq!(
        rebased,
        "file:///var/mobile/Containers/Data/Application/99999999-9999-4999-8999-999999999999/Documents/t3-composer-attachments/33333333-3333-4333-8333-333333333333-clip.png"
    );

    // Non-generated filename across containers is rejected.
    let foreign_uri = "file:///var/mobile/Containers/Data/Application/11111111-1111-4111-8111-111111111111/Documents/t3-composer-attachments/plain.png";
    assert!(matches!(
        rebase_ios_container_attachment_path(foreign_uri, new_docs),
        Err(ComposerError::InvalidAttachmentPath { .. })
    ));

    // Pre-normalization URI dot-segments, control chars, non-file schemes, and remote hosts are rejected.
    for rejected in [
        "file:///doc/t3-composer-attachments/../other",
        "file:///doc/t3-composer-attachments/%2e%2e/other",
        "file:///doc/t3-composer-attachments/%2E%2E/other",
        "file:///doc/t3-composer-attachments/./other",
        "file:///doc/t3-composer-attachments/a%2f..%2fb",
        "file:///doc/t3-composer-attachments/sub/.\t./file",
        "file:///doc/t3-composer-attachments/sub/%2e\t%2e/file",
        "file:///doc/t3-composer-attachments/sub/%2e%09%2e/file",
        "\tfile:///docs/a.png",
        "/docs/a.png\n",
        "file://remote-host/t3-composer-attachments/a.png",
        "data:text/plain,Hi",
        "content:item",
        "//remote-host/share/photo.png",
    ] {
        assert!(
            matches!(
                crate::composer::validate_attachment_path(rejected),
                Err(ComposerError::InvalidAttachmentPath { .. })
            ),
            "expected rejection for {rejected:?}"
        );
    }
}

#[test]
fn trigger_extraction_and_clean_replacement_handle_mentions_slashes_skills_and_code() {
    // @mention with explicit prefix.
    let text = "Check @file:src/main.rs please";
    let caret = "Check @file:src/main.rs".encode_utf16().count() as u32;
    let m = extract_trigger(text, caret).unwrap();
    assert_eq!(m.kind, ComposerTriggerKind::Mention);
    assert_eq!(m.prefix, Some(MentionPrefix::File));
    assert_eq!(m.query, "src/main.rs");

    // Replacing mid-sentence swallows trailing space cleanly (no double space).
    let replaced = replace_trigger_token(
        text,
        m.range_start_utf16,
        m.range_end_utf16,
        "@src/lib.rs",
        true,
        true,
    );
    assert_eq!(replaced.text, "Check @src/lib.rs please");

    // Email does NOT trigger @mention.
    assert!(extract_trigger("email alice@example.com", 23).is_none());

    // Slash command at start works; path with second slash rejected.
    let slash = extract_trigger("/plan", 5).unwrap();
    assert_eq!(slash.kind, ComposerTriggerKind::SlashCommand);
    assert_eq!(slash.query, "plan");
    assert!(extract_trigger("/usr/bin", 8).is_none());

    // Skill trigger works; currency rejected.
    let skill = extract_trigger("run ($cxc", 9).unwrap();
    assert_eq!(skill.kind, ComposerTriggerKind::Skill);
    assert_eq!(skill.query, "cxc");
    assert!(extract_trigger("costs $50", 9).is_none());

    // Markdown inline code and fenced code suppress triggers.
    assert!(extract_trigger("see `@mention`", 13).is_none());
    assert!(extract_trigger("```\n@mention", 12).is_none());

    // Emoji UTF-16 caret handling works without panicking.
    let emoji_text = "🚀 @bot";
    let utf16_end = emoji_text.encode_utf16().count() as u32;
    let em = extract_trigger(emoji_text, utf16_end).unwrap();
    assert_eq!(em.kind, ComposerTriggerKind::Mention);
    assert_eq!(em.query, "bot");
    assert_eq!(em.range_start_utf16, 3); // 🚀 (2 UTF-16 units) + ' ' (1)
}
