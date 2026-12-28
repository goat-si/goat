//! Shared vectors with desktop: `apps/web/src/sidebar/threadOrderGolden.test.ts` runs the same file through
//! `sortSettledSidebarThreads`.

use goat2_client_core::domains::conversation_find::parse_iso8601_timestamp_ms;
use goat2_client_core::domains::thread_groups::{OrderedThread, ThreadOrder, order_threads};
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    threads: Vec<Thread>,
    last_activity: Vec<String>,
    created: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    created_at: Option<String>,
    updated_at: Option<String>,
}

#[test]
fn threads_are_ordered_as_on_desktop() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("fixtures/thread-order.json")).expect("vectors");
    assert!(vectors.cases.len() > 20);
    for case in vectors.cases {
        let ms = |time: &Option<String>| time.as_deref().and_then(parse_iso8601_timestamp_ms);
        let threads: Vec<OrderedThread> = case
            .threads
            .iter()
            .map(|thread| OrderedThread {
                id: thread.id.clone(),
                created_ms: ms(&thread.created_at),
                updated_ms: ms(&thread.updated_at),
            })
            .collect();
        for (order, expected) in [
            (ThreadOrder::LastActivity, &case.last_activity),
            (ThreadOrder::Created, &case.created),
        ] {
            let ids: Vec<&String> = order_threads(&threads, order)
                .into_iter()
                .map(|place| &threads[place].id)
                .collect();
            assert_eq!(
                ids,
                expected.iter().collect::<Vec<_>>(),
                "{} {order:?}",
                case.name
            );
        }
    }
}
