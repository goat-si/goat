//! C5-24 (G16): provider move through a context handoff.
use goat2_contracts::limits::{
    CARD_FILE_FORMAT_VERSION, CARD_FILE_PENDING_HANDOFF_VERSION, LOG_FORMAT_VERSION,
    PROVIDER_SWITCHED_LINE_VERSION,
};
use goat2_contracts::*;
use serde_json::json;

/// coveredRunOrdinals is 1 <= from <= to on write as on read, so a host can't write an item its
/// readers refuse.
#[test]
fn covered_runs_are_checked_on_write() {
    for (from, to) in [(0, 1), (3, 2), (0, 0)] {
        assert!(serde_json::to_string(&CoveredRunOrdinals { from, to }).is_err());
    }
    assert_eq!(
        serde_json::to_value(CoveredRunOrdinals { from: 2, to: 2 }).unwrap(),
        json!({"from": 2, "to": 2})
    );
}

/// `from <= to` is serde-only (JSON Schema cannot compare two fields): a reversed range reads
/// as an error, so an item carrying one is refused.
#[test]
fn a_reversed_covered_range_is_refused_by_serde() {
    assert!(serde_json::from_value::<CoveredRunOrdinals>(json!({"from": 3, "to": 2})).is_err());
    let mut line: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/log_line/item_handoff.json")).unwrap();
    line["item"]["coveredRunOrdinals"] = json!({"from": 3, "to": 2});
    assert!(serde_json::from_value::<LogLine>(line).is_err());
}

/// providerHandoff is written only as true: a host without handoff delivery sends today's
/// providers frame byte for byte.
#[test]
fn provider_handoff_false_leaves_the_providers_frame_unchanged() {
    let frame: HostFrame =
        serde_json::from_str(include_str!("fixtures/host_frame/providers.json")).unwrap();
    let HostFrame::Providers {
        provider_handoff, ..
    } = &frame
    else {
        panic!("providers")
    };
    assert!(!provider_handoff);
    assert!(
        !serde_json::to_string(&frame)
            .unwrap()
            .contains("providerHandoff")
    );
}

/// A checkpoint written before C5-24 reads with no pending handoff, and one without a pending
/// handoff writes no key.
#[test]
fn an_older_fold_reads_as_no_pending_handoff() {
    let file: CardFile =
        serde_json::from_str(include_str!("fixtures/card_file/pending_steers.json")).unwrap();
    assert!(file.fold.pending_handoff.is_none());
    assert!(file.card.handoff_pending.is_none());
    let text = serde_json::to_string(&file).unwrap();
    assert!(!text.contains("pendingHandoff") && !text.contains("handoffPending"));
}

/// A provider.switched line is written as v 2 (the fence for readers without the fold); every
/// other line stays at v 1.
#[test]
fn a_provider_switch_line_is_written_as_v2() {
    let line: LogLine =
        serde_json::from_str(include_str!("fixtures/log_line/provider_switched.json")).unwrap();
    assert_eq!(line.v, PROVIDER_SWITCHED_LINE_VERSION);
    let rebuilt = LogLine::new(line.seq, line.at.clone(), line.event.clone());
    assert_eq!(rebuilt.v, 2);
    let steer: LogLine =
        serde_json::from_str(include_str!("fixtures/log_line/input_steering.json")).unwrap();
    assert_eq!(
        LogLine::new(1, "2026-11-28T10:00:00Z", steer.event).v,
        LOG_FORMAT_VERSION
    );
}

/// A checkpoint whose fold holds a pending handoff is written at v 2 too, so the fence survives
/// compaction moving the switch into a sealed segment (C5-24 delta review P1); one without stays
/// at v 1.
#[test]
fn a_checkpoint_holding_a_pending_handoff_is_written_as_v2() {
    let file: CardFile =
        serde_json::from_str(include_str!("fixtures/card_file/pending_handoff.json")).unwrap();
    let pending = LogEvent::Checkpoint(Box::new(Checkpoint {
        card: file.card.clone(),
        fold: file.fold.clone(),
    }));
    assert_eq!(
        LogLine::new(9, "2026-11-28T10:00:00Z", pending).v,
        PROVIDER_SWITCHED_LINE_VERSION
    );
    let mut fold = file.fold;
    fold.pending_handoff = None;
    let settled = LogEvent::Checkpoint(Box::new(Checkpoint {
        card: file.card,
        fold,
    }));
    assert_eq!(
        LogLine::new(9, "2026-11-28T10:00:00Z", settled).v,
        LOG_FORMAT_VERSION
    );
}

/// A card file (card.json and the index row) holding a pending handoff is v 2, so an older store
/// (which takes only v 1) rebuilds from the log and meets the fence; one without stays v 1
/// (C5-24 delta review 2).
#[test]
fn a_card_file_holding_a_pending_handoff_is_v2() {
    let file: CardFile =
        serde_json::from_str(include_str!("fixtures/card_file/pending_handoff.json")).unwrap();
    assert_eq!(file.v, 2);
    let pending = CardFile::new(file.card.clone(), file.fold.clone());
    assert_eq!(pending.v, CARD_FILE_PENDING_HANDOFF_VERSION);
    let mut fold = file.fold;
    fold.pending_handoff = None;
    assert_eq!(CardFile::new(file.card, fold).v, CARD_FILE_FORMAT_VERSION);
}
