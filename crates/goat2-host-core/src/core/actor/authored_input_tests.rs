use super::*;

fn queued(source: InputSource, text: &str) -> QueuedInput {
    QueuedInput {
        input_id: "input".into(),
        text: text.into(),
        mode: InputMode::Followup,
        source,
        attachments: vec![],
        context_records: vec![],
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        model_override: None,
        quoted_message: None,
    }
}

#[test]
fn authored_text_excludes_reference_context_and_untrusted_inputs() {
    let user = queued(InputSource::User, "Question $chosen");
    let system = queued(InputSource::System, "Wake $untrusted");
    let child = queued(
        InputSource::Child {
            thread_id: "child".into(),
        },
        "Report $child",
    );
    let mut inputs = [
        crate::core::side_chat::queued_engine_input(
            &user,
            "<parent_thread>Question $chosen</parent_thread>\n",
        ),
        crate::core::side_chat::queued_engine_input(&system, ""),
        crate::core::side_chat::queued_engine_input(&child, ""),
    ];
    assert_eq!(inputs[0].authored_text.as_deref(), Some("Question $chosen"));
    assert_eq!(inputs[1].authored_text, None);
    assert_eq!(inputs[2].authored_text, None);
    // Subsequent injected or appended content cannot change the captured original.
    inputs[0]
        .text
        .push_str("\n<goat_skill>$injected</goat_skill>");
    assert_eq!(inputs[0].authored_text.as_deref(), Some("Question $chosen"));
    assert_eq!(
        inputs[0]
            .verified_authored_range()
            .unwrap()
            .map(|r| &inputs[0].text[r]),
        Some("Question $chosen")
    );
}

#[test]
fn batched_unicode_ranges_ignore_duplicate_injected_suffix() {
    let one = queued(InputSource::User, "한글 $review");
    let two = queued(InputSource::User, "둘 $finish");
    let mut inputs = [
        crate::core::side_chat::queued_engine_input(&one, "한글 $review\n"),
        crate::core::side_chat::queued_engine_input(&two, "둘 $finish\n"),
    ];
    inputs[0].text.push_str("\n한글 $review");
    inputs[1].text.push_str("\n둘 $finish");
    for (input, expected) in inputs.iter().zip(["한글 $review", "둘 $finish"]) {
        let range = input.verified_authored_range().unwrap().unwrap();
        assert_eq!(&input.text[range.clone()], expected);
        assert!(range.end < input.text.len());
    }
}

#[test]
fn unmapped_source_disables_native_dispatch_without_discarding_the_prompt() {
    let original = queued(InputSource::User, "ordinary $review");
    let mut input = crate::core::side_chat::queued_engine_input(&original, "context\n");
    let prompt = input.text.clone();
    input.source_range = Some(0..7);
    let (range, can_dispatch) = prepare_turn_source(&mut input, &original.text);
    assert_eq!(range, None);
    assert!(!can_dispatch);
    assert_eq!(input.text, prompt);
    assert_eq!(input.verified_authored_range(), Ok(None));
}
