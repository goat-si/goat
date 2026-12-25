use goat2_contracts::ItemId;

use crate::stream_retry_recovery::{
    CompletionPlan, DeltaPlan, PreservedPartial, StreamRetryRecovery,
    suffix_prefix_boundary_overlap,
};

fn id(s: &str) -> ItemId {
    ItemId::from(s)
}

#[test]
fn normal_stream_without_retry_passes_through_unmodified() {
    let mut r = StreamRetryRecovery::default();
    assert_eq!(
        r.on_assistant_delta(&id("a1"), "Hello "),
        DeltaPlan {
            retire_streams: vec![],
            emit_text: Some("Hello ".into()),
        }
    );
    assert_eq!(
        r.on_assistant_delta(&id("a1"), "world."),
        DeltaPlan {
            retire_streams: vec![],
            emit_text: Some("world.".into()),
        }
    );
    assert_eq!(
        r.on_assistant_completed(&id("a1"), "Hello world."),
        CompletionPlan::default()
    );
}

#[test]
fn an_ignored_stream_is_never_kept_as_a_cut_answer() {
    let mut r = StreamRetryRecovery::default();
    r.ignore_stream(&id("note"));
    assert_eq!(
        r.on_assistant_delta(&id("note"), "Looking at the journal."),
        DeltaPlan::default()
    );
    r.on_provider_retry();
    assert_eq!(
        r.on_assistant_completed(&id("a1"), "It is free."),
        CompletionPlan::default()
    );
}

#[test]
fn same_item_chunked_prefix_replay_deduplicates_cleanly() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");

    assert_eq!(
        r.on_assistant_delta(&a1, "First paragraph.\n\nSecond ")
            .emit_text
            .as_deref(),
        Some("First paragraph.\n\nSecond ")
    );
    r.on_provider_retry();

    // Retry replays the already-emitted prefix in smaller chunks.
    assert_eq!(r.on_assistant_delta(&a1, "First ").emit_text, None);
    assert_eq!(r.on_assistant_delta(&a1, "paragraph.\n\n").emit_text, None);
    // Crossing the boundary emits only the new suffix.
    assert_eq!(
        r.on_assistant_delta(&a1, "Second paragraph completed.")
            .emit_text
            .as_deref(),
        Some("paragraph completed.")
    );
    // Subsequent chunks flow directly.
    assert_eq!(
        r.on_assistant_delta(&a1, " Done.").emit_text.as_deref(),
        Some(" Done.")
    );
    assert_eq!(
        r.on_assistant_completed(&a1, "First paragraph.\n\nSecond paragraph completed. Done."),
        CompletionPlan::default()
    );
}

#[test]
fn same_item_suffix_prefix_continuation_preserves_pre_retry_text_on_completion() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");

    r.on_assistant_delta(&a1, "First paragraph.\n\nSecond ");
    r.on_provider_retry();

    // Retry continues from overlapping boundary "Second " rather than byte 0.
    assert_eq!(
        r.on_assistant_delta(&a1, "Second paragraph done.")
            .emit_text
            .as_deref(),
        Some("paragraph done.")
    );

    // Engine sends ItemCompleted with only post-retry continuation text -> reconcile restores
    // pre-retry text without duplicating "Second ".
    let completed = r.on_assistant_completed(&a1, "Second paragraph done.");
    assert_eq!(
        completed.reconciled_text.as_deref(),
        Some("First paragraph.\n\nSecond paragraph done.")
    );
    assert!(!completed.restored_from_partial);
}

#[test]
fn same_item_truncated_prefix_replay_completion_keeps_full_prior_without_duplicating() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");

    r.on_assistant_delta(&a1, "First paragraph.\n\nSecond ");
    r.on_provider_retry();
    assert_eq!(r.on_assistant_delta(&a1, "First ").emit_text, None);

    // Completing with only the shorter replayed prefix must keep the richer pre-retry text,
    // never appending "First " to the end.
    let completed = r.on_assistant_completed(&a1, "First ");
    assert_eq!(
        completed.reconciled_text.as_deref(),
        Some("First paragraph.\n\nSecond ")
    );
}

#[test]
fn same_item_partial_prefix_false_positive_rolls_back_and_preserves_progress() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");

    r.on_assistant_delta(&a1, "First paragraph.");
    r.on_provider_retry();

    // Matches "First " initially, then diverges into a different sentence.
    assert_eq!(r.on_assistant_delta(&a1, "First ").emit_text, None);
    assert_eq!(
        r.on_assistant_delta(&a1, "revised summary.")
            .emit_text
            .as_deref(),
        Some("\n\nFirst revised summary.")
    );

    // If engine completion only reports the post-retry text, reconcile preserves pre-retry text.
    let completed = r.on_assistant_completed(&a1, "First revised summary.");
    assert_eq!(
        completed.reconciled_text.as_deref(),
        Some("First paragraph.\n\nFirst revised summary.")
    );
    assert!(!completed.restored_from_partial);
}

#[test]
fn new_item_superseding_replay_retires_prior_without_duplicate_output() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");
    let a2 = id("a2");

    r.on_assistant_delta(&a1, "First paragraph.\n\nSecond ");
    r.on_provider_retry();

    // Buffered while strictly matching a prefix of a1 (zero duplicate display).
    let step1 = r.on_assistant_delta(&a2, "First paragraph.\n\n");
    assert!(step1.retire_streams.is_empty());
    assert_eq!(step1.emit_text, None);

    // Overtakes a1 -> atomically retires a1 and emits full a2 text.
    let step2 = r.on_assistant_delta(&a2, "Second paragraph done.");
    assert_eq!(step2.retire_streams, vec![a1.clone()]);
    assert_eq!(
        step2.emit_text.as_deref(),
        Some("First paragraph.\n\nSecond paragraph done.")
    );

    // Completion leaves zero duplicate flush partials.
    let done = r.on_assistant_completed(&a2, "First paragraph.\n\nSecond paragraph done.");
    assert!(done.flush_partials.is_empty());
    assert!(done.retire_streams.is_empty());
    assert!(r.unfinished_retirements().is_empty());
}

#[test]
fn new_item_non_overlapping_preserves_prior_in_chronological_order() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");
    let a2 = id("a2");

    r.on_assistant_delta(&a1, "Part 1 analysis.");
    r.on_provider_retry();

    let step = r.on_assistant_delta(&a2, "Part 2 conclusion.");
    assert!(step.retire_streams.is_empty());
    assert_eq!(step.emit_text.as_deref(), Some("Part 2 conclusion."));

    // On completion of a2, a1 is flushed first so timeline stays chronological.
    let done = r.on_assistant_completed(&a2, "Part 2 conclusion.");
    assert_eq!(
        done.flush_partials,
        vec![PreservedPartial {
            item_id: a1,
            text: "Part 1 analysis.".into(),
        }]
    );
    assert_eq!(done.reconciled_text, None);
}

#[test]
fn new_item_blank_completion_still_flushes_earlier_awaiting_partial_chronologically() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");
    let a2 = id("a2");

    r.on_assistant_delta(&a1, "Part 1 analysis.");
    r.on_provider_retry();
    r.on_assistant_delta(&a2, "Part 2 draft.");

    let done = r.on_assistant_completed(&a2, "   ");
    assert!(done.restored_from_partial);
    assert_eq!(done.reconciled_text.as_deref(), Some("Part 2 draft."));
    assert_eq!(
        done.flush_partials,
        vec![PreservedPartial {
            item_id: a1,
            text: "Part 1 analysis.".into(),
        }]
    );
}

#[test]
fn new_item_boundary_overlap_deduplicates_suffix_prefix_cleanly() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");
    let a2 = id("a2");

    r.on_assistant_delta(&a1, "First paragraph.\n\nSecond ");
    r.on_provider_retry();

    let step = r.on_assistant_delta(&a2, "Second paragraph done.");
    assert_eq!(step.emit_text.as_deref(), Some("paragraph done."));

    let done = r.on_assistant_completed(&a2, "Second paragraph done.");
    assert_eq!(
        done.flush_partials,
        vec![PreservedPartial {
            item_id: a1,
            text: "First paragraph.\n\nSecond ".into(),
        }]
    );
    assert_eq!(done.reconciled_text.as_deref(), Some("paragraph done."));
}

#[test]
fn retry_exhaustion_preserves_richest_partial_and_drops_redundant_prefix_stream() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");
    let a2 = id("a2");

    r.on_assistant_delta(&a1, "Complete analysis before network drop.");
    r.on_provider_retry();
    // Attempt 2 starts replaying prefix then exhausts retries before overtaking a1.
    assert_eq!(r.on_assistant_delta(&a2, "Complete ").emit_text, None);

    // On finish_run exhaustion, redundant a2 is retired while richer a1 remains intact.
    assert_eq!(r.unfinished_retirements(), vec![a2]);
}

#[test]
fn blank_completion_after_retry_restores_preserved_partial_text() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");

    r.on_assistant_delta(&a1, "Preserved partial response.");
    r.on_provider_retry();

    let done = r.on_assistant_completed(&a1, "   ");
    assert_eq!(
        done.reconciled_text.as_deref(),
        Some("Preserved partial response.")
    );
    assert!(done.restored_from_partial);
}

#[test]
fn multi_retry_and_multibyte_utf8_boundaries_are_safe() {
    let mut r = StreamRetryRecovery::default();
    let a1 = id("a1");

    r.on_assistant_delta(&a1, "안녕하세요 🚀 첫 문단.\n\n두번째 ");
    r.on_provider_retry();
    assert_eq!(r.on_assistant_delta(&a1, "안녕하세요 🚀 ").emit_text, None);
    assert_eq!(
        r.on_assistant_delta(&a1, "첫 문단.\n\n두번째 완료.")
            .emit_text
            .as_deref(),
        Some("완료.")
    );

    // Second retry in the same turn snapshots the full reconciled text so far.
    r.on_provider_retry();
    assert_eq!(
        r.on_assistant_delta(&a1, "안녕하세요 🚀 첫 문단.\n\n두번째 완료. 세번째!")
            .emit_text
            .as_deref(),
        Some(" 세번째!")
    );
}

#[test]
fn short_single_char_boundary_never_false_matches() {
    assert_eq!(suffix_prefix_boundary_overlap("foo a", "a bar"), 0);
    assert_eq!(suffix_prefix_boundary_overlap("Done.", ". Next"), 0);
    assert_eq!(
        suffix_prefix_boundary_overlap("Hello\n\nSecond ", "Second paragraph"),
        "Second ".len()
    );
}
