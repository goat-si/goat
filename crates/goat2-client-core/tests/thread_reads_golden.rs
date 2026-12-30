//! Shared vectors with desktop (`apps/web/src/threads/threadReadsGolden.test.ts`) and both phones.

use goat2_client_core::domains::thread_reads::shows_unread;
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    unread: bool,
    applied_seq: u64,
    seq: Option<u64>,
    shown: bool,
}

#[test]
fn a_waiting_read_shows_as_on_desktop() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("fixtures/thread-reads.json")).expect("vectors");
    assert!(vectors.cases.len() >= 6);
    for case in vectors.cases {
        assert_eq!(
            shows_unread(case.unread, case.applied_seq, case.seq),
            case.shown,
            "{}",
            case.name
        );
    }
}
