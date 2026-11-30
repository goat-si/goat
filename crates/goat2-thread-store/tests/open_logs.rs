//! The store keeps at most StoreOptions::max_open_logs append handles open (lane G's Dev gate:
//! one handle per touched thread hit a 256 open-file limit). A handle closed by the cap reopens
//! on the thread's next append, checked against what the store wrote.

mod common;

use common::*;
use goat2_thread_store::{Store, StoreError, StoreOptions, testing};
use std::path::Path;

fn open_capped(dir: &Path, cap: usize) -> Store {
    Store::open(
        dir,
        StoreOptions {
            max_open_logs: cap,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

#[test]
fn open_append_handles_stay_under_the_cap_and_logs_stay_whole() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_capped(dir.path(), 3);
    let ids: Vec<String> = (0..8).map(|n| format!("t{n}")).collect();
    for id in &ids {
        store
            .create_thread(Some(tid(id)), created(id, "/w"))
            .unwrap();
        assert!(testing::open_logs(&store) <= 3);
    }
    for round in 0..3 {
        for id in &ids {
            store
                .append(
                    &tid(id),
                    full_run(&format!("r{round}"), &format!("i{round}"), "x"),
                )
                .unwrap();
            assert!(testing::open_logs(&store) <= 3);
        }
    }
    assert_eq!(testing::open_logs(&store), 3);
    for id in &ids {
        let (card, fold) = replay(dir.path(), id);
        assert!(
            same_card(&card, &store.card(&tid(id)).unwrap().unwrap()),
            "{id}"
        );
        assert_eq!(fold, store.fold(&tid(id)).unwrap().unwrap(), "{id}");
        assert_eq!(fold.counters.runs, 3, "{id}");
    }
    drop(store);
    let store = open_capped(dir.path(), 3);
    for id in &ids {
        assert_eq!(store.fold(&tid(id)).unwrap().unwrap().counters.runs, 3);
    }
}

/// Lane C: a handle reopened after the cap closed it never appends to a file changed outside the
/// store; the thread is quarantined like one a read found replaced, and the file is left as is.
#[test]
fn a_reopened_handle_refuses_a_log_changed_outside_the_store() {
    // A same-length file swapped in is caught by its inode, which only unix has; on Windows the
    // reopen checks the length alone.
    let cases: &[&str] = if cfg!(unix) {
        &["replaced", "truncated", "grown"]
    } else {
        &["truncated", "grown"]
    };
    for &case in cases {
        let dir = tempfile::tempdir().unwrap();
        let store = open_capped(dir.path(), 1);
        let (t, u) = (tid("t"), tid("u"));
        store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap();
        store
            .create_thread(Some(u.clone()), created("u", "/w"))
            .unwrap();
        store.append(&t, vec![input("i1", "one")]).unwrap();
        // u's append closes t's handle.
        store.append(&u, vec![input("j1", "one")]).unwrap();
        assert_eq!(testing::open_logs(&store), 1);
        let path = log_path(dir.path(), "t");
        let text = std::fs::read(&path).unwrap();
        match case {
            "replaced" => {
                // Same bytes, another file: renamed over the log.
                let copy = path.with_extension("copy");
                std::fs::write(&copy, &text).unwrap();
                std::fs::rename(&copy, &path).unwrap();
            }
            "truncated" => {
                let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
                file.set_len(text.len() as u64 - 3).unwrap();
            }
            _ => {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap();
                file.write_all(b"{}\n").unwrap();
            }
        }
        let before = std::fs::read(&path).unwrap();
        let err = store.append(&t, vec![input("i2", "two")]).unwrap_err();
        assert!(
            matches!(&err, StoreError::CorruptLog { detail, .. } if detail.contains("outside the store")),
            "{case}: {err:?}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "{case}: nothing appended"
        );
        // Quarantined: later appends are refused too, and the other thread is unaffected.
        assert!(
            matches!(
                store.append(&t, vec![input("i3", "three")]),
                Err(StoreError::CorruptLog { .. })
            ),
            "{case}"
        );
        store.append(&u, vec![input("j2", "two")]).unwrap();
    }
}

/// A handle that is still open keeps working (no reopen, no check) and a fresh store's first
/// append opens one after the tail check.
#[test]
fn an_open_handle_is_reused_and_a_first_append_after_open_works() {
    let dir = tempfile::tempdir().unwrap();
    {
        let store = open_capped(dir.path(), 4);
        store
            .create_thread(Some(tid("t")), created("t", "/w"))
            .unwrap();
        for n in 0..5 {
            store
                .append(&tid("t"), vec![input(&format!("i{n}"), "x")])
                .unwrap();
        }
        assert_eq!(testing::open_logs(&store), 1);
    }
    let store = open_capped(dir.path(), 4);
    assert_eq!(testing::open_logs(&store), 0);
    store.append(&tid("t"), vec![input("i9", "y")]).unwrap();
    assert_eq!(testing::open_logs(&store), 1);
    assert_eq!(store.fold(&tid("t")).unwrap().unwrap().counters.inputs, 6);
    let (_, fold) = replay(dir.path(), "t");
    assert_eq!(fold.counters.inputs, 6);
}
