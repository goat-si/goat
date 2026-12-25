//! A board is no way around the count: every wake a post causes goes on from the run that wrote it and from the thread
//! that waited for it.

use goat2_contracts::{
    BoardEventKind, BoardId, BoardMemberId, BoardMembersInput, BoardPostInput, BoardTrustPartition,
    ThreadId,
};
use goat2_host_ports::board::{
    AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardService as _, BoardStore as _,
};
use serde_json::json;

use super::worker_of;
use super::world::{World, eventually, ok, outcome};

/// A board of `owner` that every thread of `members` is on, with the member id of each.
fn board(w: &World, owner: &ThreadId, members: &[&ThreadId]) -> (BoardId, Vec<BoardMemberId>) {
    let store = w.host.board().store();
    let personal = BoardTrustPartition::Personal;
    let board = (store.create_board(owner, personal, BoardEffectiveWakePolicy::Always))
        .unwrap()
        .board_id;
    let member = |thread: &&ThreadId| store.add_child(&board, thread, personal).unwrap().member_id;
    let ids = members.iter().map(member).collect();
    (board, ids)
}

async fn post(w: &World, from: &ThreadId, board: &BoardId, to: &[BoardMemberId], text: &str) {
    let post = json!({
        "boardId": board, "kind": "instruction", "text": text, "to": to, "clientRequestId": text.replace(' ', "-")
    });
    w.tool(&w.caller(from).await, "board.post", post).await;
}

/// The run of `thread` parks a wait for the next post and ends.
async fn park(w: &World, thread: &ThreadId, board: &BoardId) {
    let summary = w.host.board().store().summary(board).unwrap().unwrap();
    let wait = json!({"boardId": board, "epoch": summary.epoch, "afterSeq": summary.high_water});
    w.tool(&w.caller(thread).await, "board.wait", wait).await;
    w.finish(thread, "I am waiting.").await;
}

/// Waits until `thread` runs for its wake number `n` from a board.
async fn woken(w: &World, thread: &ThreadId, n: usize) {
    eventually(&format!("board wake {n} of {thread}"), || {
        w.inputs(thread, "[board wake]").len() == n && w.active_run(thread).is_some()
    })
    .await;
    w.caller(thread).await;
}

/// Two bots that park a wait and answer each other on a board are counted like any two bots.
#[tokio::test]
async fn waits_on_a_board_do_not_reset_the_count() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    let (board, _) = board(&w, &a, &[&b]);
    w.person(&b, "wait for the plan").await;
    park(&w, &b, &board).await;
    w.person(&a, "write the plan").await;
    for turn in 1..=4usize {
        let (from, to) = if turn % 2 == 1 { (&a, &b) } else { (&b, &a) };
        post(&w, from, &board, &[], &format!("post {turn}")).await;
        woken(&w, to, turn.div_ceil(2)).await;
        if turn < 4 {
            park(&w, from, &board).await;
        }
    }
    // The fourth hand-off was the last one. A further bot is out of reach.
    assert_ne!(
        outcome(&w.send(&w.caller(&a).await, &c, "one more").await),
        "sent"
    );
    assert!(w.inputs(&c, "one more").is_empty());
    w.host.shutdown().await;
}

/// A post of a worker counts as its bot's.
#[tokio::test]
async fn a_worker_on_a_board_goes_on_with_the_count() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "compare the prices").await;
    ok(&w.send(&w.caller(&a).await, &b, "hop one").await);
    w.read(&b, "hop one").await;
    let worker = worker_of(&w, &w.caller(&b).await, "ask on the board").await;
    let (board, ids) = board(&w, &a, &[&c, &worker]);
    w.caller(&worker).await;
    post(&w, &worker, &board, &ids[..1], "please check").await;
    woken(&w, &c, 1).await;
    let flows = w.flows();
    let hop = (flows.iter().flat_map(|f| &f.hops)).find(|h| h.to_thread == c);
    assert_eq!(hop.map(|h| h.hop), Some(2), "{flows:?}");
    w.host.shutdown().await;
}

/// An ordinary thread between two bots does not break the chain.
#[tokio::test]
async fn an_ordinary_thread_on_a_board_goes_on_with_the_count() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    let thread = w.ordinary_thread("notes").await;
    w.person(&a, "compare the prices").await;
    ok(&w.send(&w.caller(&a).await, &b, "hop one").await);
    w.read(&b, "hop one").await;
    ok(&w.send(&w.caller(&b).await, &thread, "note this").await);
    w.read(&thread, "note this").await;
    let (board, ids) = board(&w, &a, &[&c, &thread]);
    post(&w, &thread, &board, &ids[..1], "please check").await;
    woken(&w, &c, 1).await;
    let flows = w.flows();
    let hop = (flows.iter().flat_map(|f| &f.hops)).find(|h| h.to_thread == c);
    assert_eq!(hop.map(|h| h.hop), Some(3), "{flows:?}");
    w.host.shutdown().await;
}

/// The bot is told that nothing came. The person's work it does then is still the person's.
#[tokio::test]
async fn a_wait_on_a_board_that_times_out_keeps_its_place() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let (board, _) = board(&w, &a, &[&b]);
    w.person(&a, "wait a moment for the plan").await;
    let summary = w.host.board().store().summary(&board).unwrap().unwrap();
    let wait = json!({
        "boardId": board, "epoch": summary.epoch, "afterSeq": summary.high_water, "timeoutMs": 1000
    });
    w.tool(&w.caller(&a).await, "board.wait", wait).await;
    w.finish(&a, "I am waiting.").await;
    woken(&w, &a, 1).await;
    ok(&w.send(&w.caller(&a).await, &b, "where is the plan").await);
    w.finish(&a, "No plan yet, I asked Scout.").await;
    eventually("its answer in the chat", || {
        (w.person_reads(&a)).contains(&"No plan yet, I asked Scout.".to_owned())
    })
    .await;
    w.host.shutdown().await;
}

/// The person posts on the board of `bot`, so `bot` works in a run nobody sees.
async fn internal_run(w: &World, bot: &ThreadId) {
    let (board, _) = board(w, bot, &[]);
    let owner = (w.host.board().store())
        .members(
            &AuthenticatedPrincipal::Person,
            &BoardMembersInput {
                board_id: board.clone(),
                include_inactive: false,
            },
        )
        .unwrap()
        .members
        .remove(0)
        .member_id;
    let post = BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: board,
        kind: BoardEventKind::Instruction,
        text: "review the plan".into(),
        to: vec![owner],
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: vec![],
        client_request_id: "review".into(),
    };
    (w.host.board().service())
        .post(&AuthenticatedPrincipal::Person, post)
        .await
        .unwrap();
    woken(w, bot, 1).await;
}

/// `a` got the result it waits for and is writing the person's answer.
async fn answering(w: &World, a: &ThreadId, b: &ThreadId) {
    w.person(a, "what does it cost").await;
    ok(&w.send(&w.caller(a).await, b, "look it up").await);
    w.finish(a, "I asked Scout.").await;
    w.read(b, "look it up").await;
    w.finish(b, "It costs 42.").await;
    w.read(a, "It costs 42.").await;
    w.caller(a).await;
}

/// Hidden work of another bot waits for its own run. In the run that answers the person it would hide the answer.
#[tokio::test]
async fn hidden_work_does_not_hide_an_answer_the_person_waits_for() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    internal_run(&w, &c).await;
    let cc = w.caller(&c).await;
    answering(&w, &a, &b).await;
    ok(&w.send(&cc, &a, "look at the plan").await);
    w.finish(&a, "It costs 42, says Scout.").await;
    eventually("the answer in the chat", || {
        (w.person_reads(&a)).contains(&"It costs 42, says Scout.".to_owned())
    })
    .await;
    w.read(&a, "look at the plan").await;
    w.finish(&a, "The plan is fine.").await;
    assert!(!(w.person_reads(&a)).contains(&"The plan is fine.".to_owned()));
    w.host.shutdown().await;
}

/// Both kinds wait in the queue. Each gets its own run.
#[tokio::test]
async fn hidden_work_and_a_request_in_the_queue_run_one_after_the_other() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    internal_run(&w, &c).await;
    let cc = w.caller(&c).await;
    w.person(&a, "what does it cost").await;
    let ca = w.caller(&a).await;
    w.person(&b, "stay busy").await;
    w.caller(&b).await;
    ok(&w.queue(&cc, &b, "look at the plan").await);
    ok(&w.queue(&ca, &b, "look it up").await);
    w.finish(&b, "Done.").await;
    w.read(&b, "look at the plan").await;
    w.finish(&b, "The plan is fine.").await;
    w.read(&b, "look it up").await;
    w.finish(&b, "It costs 42.").await;
    eventually("only the answer to the request in the chat", || {
        (w.person_reads(&b)).contains(&"It costs 42.".to_owned())
    })
    .await;
    assert!(!(w.person_reads(&b)).contains(&"The plan is fine.".to_owned()));
    w.host.shutdown().await;
}
