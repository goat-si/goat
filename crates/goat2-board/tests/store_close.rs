//! Closing boards: for the deletion of their thread, and when nobody uses them.

mod common;

use std::sync::Arc;

use common::{Fixture, fixture};
use goat2_board::store::{BoardStore, FileBoardStore};
use goat2_board::{AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardError};
use goat2_contracts::{BoardId, BoardTrustPartition, BoardWaitInput, BoardWaitResult, ThreadId};

/// The fixture's store as the host holds it, over the same folder and clock.
fn shared(f: Fixture) -> (Fixture, Arc<FileBoardStore>) {
    let Fixture {
        dir,
        clock,
        store,
        owner,
        board,
    } = f;
    drop(store);
    let elsewhere = dir.path().join("unused");
    let store = Arc::new(common::open_store(dir.path(), &clock));
    let unused = common::open_store(&elsewhere, &clock);
    let f = Fixture {
        dir,
        clock,
        store: unused,
        owner,
        board,
    };
    (f, store)
}

fn park(store: &FileBoardStore, board: &BoardId, thread: &str) {
    let caller = AuthenticatedPrincipal::personal_thread(ThreadId::new(thread));
    let summary = store.summary(board).unwrap().unwrap();
    let input = BoardWaitInput {
        board_id: board.clone(),
        epoch: summary.epoch,
        after_seq: summary.high_water,
        filter: Default::default(),
        timeout_ms: Some(60_000),
        until_answer_to: None,
    };
    let parked = store.wait(&caller, &input).unwrap();
    assert!(matches!(parked, BoardWaitResult::Parked { .. }));
}

/// While a board is closed for a delete none of its files is open (its folder can be moved, on
/// Windows too), every call answers Busy and no board is made. Every holder has to let go. When
/// the delete did not happen the board is as it was.
#[test]
fn a_board_closed_for_a_delete_opens_again_when_the_delete_fails() {
    let (f, store) = shared(fixture());
    let person = AuthenticatedPrincipal::Person;
    let input = f.input(goat2_contracts::BoardEventKind::Progress, "kept", "k");
    store
        .post(&person, &input, &goat2_board::validate::NoAttachments)
        .unwrap();
    let before = store.summary(&f.board).unwrap().unwrap();
    let (first, second) = (
        store.close_for_delete(&f.owner).unwrap(),
        store.close_for_delete(&f.owner).unwrap(),
    );
    let (folder, moved) = (f.dir.path().join("thr_owner"), f.dir.path().join("moved"));
    std::fs::rename(&folder, &moved).unwrap();
    std::fs::rename(&moved, &folder).unwrap();
    drop(first);
    assert_eq!(store.summary(&f.board).unwrap_err(), BoardError::Busy);
    let made = store.create_board(
        &f.owner,
        BoardTrustPartition::Personal,
        BoardEffectiveWakePolicy::Always,
    );
    assert_eq!(made.unwrap_err(), BoardError::Busy);
    assert!(store.is_going(&f.board));
    drop(second);
    assert_eq!(store.summary(&f.board).unwrap().unwrap(), before);
    assert!(!store.is_going(&f.board));
}

/// After the delete there is no board, and a call that comes late does not bring the thread's folder
/// back. The other threads that waited on the board are told once; a thread restored under the same
/// id can have a board again.
#[test]
fn a_deleted_board_tells_its_waiters_and_stays_gone() {
    let (f, store) = shared(fixture());
    for thread in ["thr_a", "thr_b"] {
        store
            .add_child(
                &f.board,
                &ThreadId::new(thread),
                BoardTrustPartition::Personal,
            )
            .unwrap();
        park(&store, &f.board, thread);
    }
    park(&store, &f.board, "thr_owner");
    let copying = store.close_for_delete(&f.owner).unwrap();
    let closed = store.close_for_delete(&f.owner).unwrap();
    let folder = f.dir.path().join("thr_owner");
    std::fs::remove_dir_all(&folder).unwrap();
    let mut told: Vec<_> = (closed.deleted().into_iter())
        .inspect(|wake| assert!(wake.text.contains("was deleted"), "{}", wake.text))
        .map(|wake| wake.thread.to_string())
        .collect();
    told.sort();
    assert_eq!(told, ["thr_a", "thr_b"], "the owner is gone itself");
    assert!(copying.deleted().is_empty(), "told twice");
    assert_eq!(store.summary(&f.board).unwrap(), None);
    let make = || {
        store.create_board(
            &f.owner,
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
    };
    assert_eq!(make().unwrap_err(), BoardError::NotFound);
    assert!(!folder.exists(), "the thread's folder came back");
    std::fs::create_dir(&folder).unwrap();
    make().unwrap();
}

/// A call that is using the board ends first; the ones after it find the board closed.
#[test]
fn a_delete_waits_for_the_calls_on_the_board() {
    let (f, store) = shared(fixture());
    let posting: Vec<_> = (0..4)
        .map(|n| {
            let (store, input) = (
                Arc::clone(&store),
                (0..50)
                    .map(|i| {
                        let key = format!("{n}-{i}");
                        f.input(goat2_contracts::BoardEventKind::Progress, "x", &key)
                    })
                    .collect::<Vec<_>>(),
            );
            std::thread::spawn(move || {
                for input in input {
                    let person = AuthenticatedPrincipal::Person;
                    match store.post(&person, &input, &goat2_board::validate::NoAttachments) {
                        Ok(_) | Err(BoardError::Busy | BoardError::NotFound) => {}
                        Err(error) => panic!("{error}"),
                    }
                }
            })
        })
        .collect();
    let closed = store.close_for_delete(&f.owner).unwrap();
    std::fs::rename(f.dir.path().join("thr_owner"), f.dir.path().join("gone")).unwrap();
    drop(closed);
    for thread in posting {
        thread.join().unwrap();
    }
    assert_eq!(store.summary(&f.board).unwrap(), None);
}

/// An idle board gives its files back and keeps everything, how far each member read included. One
/// that a thread waits on stays open: its wait lives in memory too.
#[test]
fn an_idle_board_is_closed_and_a_waited_on_one_is_not() {
    let (f, store) = shared(fixture());
    let reader = ThreadId::new("thr_reader");
    store
        .add_child(&f.board, &reader, BoardTrustPartition::Personal)
        .unwrap();
    let read = goat2_contracts::BoardReadInput {
        tail: None,
        seqs: vec![],
        channel: None,
        compact: false,
        board_id: f.board.clone(),
        after_seq: None,
        epoch: None,
        limit: None,
        query: None,
    };
    let caller = AuthenticatedPrincipal::personal_thread(reader.clone());
    let high_water = store.read(&caller, &read).unwrap().high_water;
    assert_eq!(store.open_boards(), std::slice::from_ref(&f.board));
    assert!(store.close_idle(&f.board).unwrap());
    assert!(store.open_boards().is_empty());
    let (_, snapshot) = store.stall_snapshot(&f.board).unwrap();
    let member = (snapshot.members.iter()).find(|m| m.thread_key == reader);
    assert_eq!(member.unwrap().last_read_seq, high_water);
    park(&store, &f.board, "thr_reader");
    assert!(!store.close_idle(&f.board).unwrap());
    assert_eq!(store.open_boards().len(), 1);
}
