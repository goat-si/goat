//! `lastSettledTurnId` on `Fold` and `thread_caught_up`: the newest run that finished.
use goat2_contracts::{CardFile, HostFrame};
use serde_json::Value;

const CARD: &str = include_str!("fixtures/card_file/last_settled_turn.json");
const FRAME: &str = include_str!("fixtures/host_frame/thread_caught_up_last_settled_turn.json");

#[test]
fn the_fold_and_the_caught_up_frame_keep_the_last_settled_turn() {
    let file: CardFile = serde_json::from_str(CARD).unwrap();
    let file = serde_json::to_value(file).unwrap();
    assert_eq!(file["fold"]["lastSettledTurnId"], "run-1");
    let frame: HostFrame = serde_json::from_str(FRAME).unwrap();
    let frame = serde_json::to_value(frame).unwrap();
    assert_eq!(frame["lastSettledTurnId"], "run-1");
}

/// Files and frames written before the field read as unknown and write no key.
#[test]
fn older_files_and_frames_read_without_it() {
    let file: CardFile =
        serde_json::from_str(include_str!("fixtures/card_file/example.json")).unwrap();
    assert!(
        !serde_json::to_string(&file)
            .unwrap()
            .contains("lastSettledTurnId")
    );
    let frame: HostFrame =
        serde_json::from_str(include_str!("fixtures/host_frame/thread_caught_up.json")).unwrap();
    assert!(
        !serde_json::to_string(&frame)
            .unwrap()
            .contains("lastSettledTurnId")
    );
}

#[test]
fn null_is_refused() {
    let mut file: Value = serde_json::from_str(CARD).unwrap();
    file["fold"]["lastSettledTurnId"] = Value::Null;
    assert!(serde_json::from_value::<CardFile>(file).is_err());
    let mut frame: Value = serde_json::from_str(FRAME).unwrap();
    frame["lastSettledTurnId"] = Value::Null;
    assert!(serde_json::from_value::<HostFrame>(frame).is_err());
}
