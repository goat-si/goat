//! Identical file lists asked at the same time share one read, and a list of one run does only its
//! own work. Git processes are counted with git_probe, never timed.

use std::sync::atomic::Ordering;

use super::*;
use crate::checkpoint::git_probe;

const LONG: Duration = Duration::from_secs(60);

/// Waits for a state the test itself caused (bounded only so a failure ends).
async fn until(what: impl Fn() -> bool) {
    let reached = async {
        while !what() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(LONG, reached)
        .await
        .expect("the awaited state is reached");
}

/// One `turn` list request of `fx.thread`, on its own task as the host serves it.
fn ask(
    fx: &Fixture,
    thread: &ThreadId,
    run: Option<&str>,
    active: Option<&str>,
) -> tokio::task::JoinHandle<DiffList> {
    ask_as(ListCaller::Local, fx, thread, run, active)
}

fn ask_as(
    caller: ListCaller,
    fx: &Fixture,
    thread: &ThreadId,
    run: Option<&str>,
    active: Option<&str>,
) -> tokio::task::JoinHandle<DiffList> {
    let (svc, thread, cwd) = (fx.svc.clone(), thread.clone(), fx.cwd().to_owned());
    let (run, active) = (run.map(RunId::new), active.map(RunId::new));
    tokio::spawn(async move {
        svc.diff_list_for(
            caller,
            &thread,
            &cwd,
            &DiffScope::Turn,
            run.as_ref(),
            false,
            active.as_ref(),
            active.as_ref(),
            None,
        )
        .await
    })
}

fn key(fx: &Fixture, thread: &ThreadId, run: &str, active: Option<&str>) -> RunListKey {
    RunListKey {
        caller: ListCaller::Local,
        thread: thread.clone(),
        cwd: fx.cwd().to_owned(),
        scope: DiffScope::Turn,
        run: RunId::new(run),
        ignore_whitespace: false,
        base_ref: None,
        active: active.map(RunId::new),
        latest: active.map(RunId::new),
    }
}

fn callers(fx: &Fixture, run: &str, active: Option<&str>) -> usize {
    fx.svc.run_lists.callers(&key(fx, &fx.thread, run, active))
}

async fn active_turn(fx: &Fixture) {
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    fx.svc
        .before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
        .await;
    write(&fx.repo, "b.txt", "live\n");
}

#[tokio::test]
async fn eight_identical_run_lists_run_at_most_twice() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let before = git_probe::started(&fx.repo).len();
    let alone = ask(&fx, &fx.thread, Some("run-1"), None).await.unwrap();
    let one = git_probe::started(&fx.repo).len() - before;

    let hold = git_probe::hold(&fx.repo, "");
    let asked: Vec<_> = (0..8)
        .map(|_| ask(&fx, &fx.thread, Some("run-1"), None))
        .collect();
    until(|| hold.reached() == 8 || callers(&fx, "run-1", None) == 8).await;
    hold.open();
    for list in asked {
        assert_eq!(list.await.unwrap(), alone);
    }
    let eight = git_probe::started(&fx.repo).len() - before - one;
    println!("git processes: one run list {one}, eight at once {eight}");
    assert!(
        eight <= 2 * one,
        "eight identical lists started {eight} git processes; one starts {one}"
    );
}

#[tokio::test]
async fn a_run_list_asked_after_a_change_sees_it_while_an_older_read_runs() {
    for scoped in [true, false] {
        let fx = Fixture::new();
        active_turn(&fx).await;
        let run = scoped.then_some("run-2");
        // The older read has staged the folder already when it stops here.
        let hold = git_probe::hold(&fx.repo, "write-tree");
        let older = ask(&fx, &fx.thread, Some("run-2"), Some("run-2"));
        until(|| hold.reached() == 1).await;
        let joinable = !fx.svc.live_inflight.lock().unwrap().is_empty();
        write(&fx.repo, "late.txt", "after the older read\n");
        let newer = ask(&fx, &fx.thread, run, Some("run-2"));
        until(|| match (scoped, joinable) {
            (_, true) => fx.svc.live_waiter_count.load(Ordering::SeqCst) == 1,
            (true, false) => callers(&fx, "run-2", Some("run-2")) == 2,
            (false, false) => !fx.svc.live_inflight.lock().unwrap().is_empty(),
        })
        .await;
        hold.open();
        assert_eq!(paths(&older.await.unwrap()).len(), 1);
        let newer = paths(&newer.await.unwrap());
        assert!(
            newer.iter().any(|(path, _)| path == "late.txt"),
            "scoped {scoped}: the newer list misses the change: {newer:?}"
        );
    }
}

#[tokio::test]
async fn a_first_caller_that_leaves_stops_no_one_else() {
    let fx = Fixture::new();
    active_turn(&fx).await;
    let hold = git_probe::hold(&fx.repo, "write-tree");
    let first = ask(&fx, &fx.thread, Some("run-2"), Some("run-2"));
    until(|| hold.reached() == 1).await;
    let others: Vec<_> = (0..3)
        .map(|_| ask(&fx, &fx.thread, Some("run-2"), Some("run-2")))
        .collect();
    until(|| {
        fx.svc.live_waiter_count.load(Ordering::SeqCst) == 3
            || callers(&fx, "run-2", Some("run-2")) == 4
    })
    .await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    hold.open();
    for list in others {
        let list = list.await.unwrap();
        assert_eq!(list.state, DiffListState::Ready, "{list:?}");
    }
}

#[tokio::test]
async fn a_waiting_live_list_takes_over_when_the_capturing_caller_leaves() {
    let fx = Fixture::new();
    active_turn(&fx).await;
    let folder = fx.svc.lock_for(&fx.repo).await;
    let held = folder.lock().await;
    let first = ask(&fx, &fx.thread, None, Some("run-2"));
    until(|| fx.svc.live_inflight.lock().unwrap().len() == 1).await;
    let second = ask(&fx, &fx.thread, None, Some("run-2"));
    until(|| fx.svc.live_waiter_count.load(Ordering::SeqCst) == 1).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    drop(held);
    let list = second.await.unwrap();
    assert_eq!(list.state, DiffListState::Ready, "{list:?}");
}

#[tokio::test]
async fn a_panic_in_a_run_list_does_not_wedge_the_next_one() {
    let fx = Fixture::new();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    fx.svc.set_linked_pull_requests(Arc::new(move |_| {
        assert!(calls.fetch_add(1, Ordering::SeqCst) > 0, "broken link read");
        Vec::new()
    }));
    let list = || {
        let (svc, thread, cwd) = (fx.svc.clone(), fx.thread.clone(), fx.cwd().to_owned());
        tokio::spawn(async move {
            let run = RunId::new("run-1");
            svc.diff_list(&thread, &cwd, &DiffScope::Pr, Some(&run), false, None)
                .await
        })
    };
    assert!(list().await.unwrap_err().is_panic());
    let next = tokio::time::timeout(LONG, list())
        .await
        .expect("not wedged");
    assert_eq!(next.unwrap().scope, DiffScope::Pr);
}

#[tokio::test]
async fn two_threads_and_lists_without_a_run_never_share() {
    let fx = Fixture::new();
    let other = ThreadId::new("thread-2");
    std::fs::create_dir_all(fx.data.join("threads").join(other.as_str())).unwrap();
    for (thread, file) in [(&fx.thread, "a.txt"), (&other, "b.txt")] {
        // The same run id in both threads: only the thread tells them apart.
        let run = RunId::new("run-1");
        fx.svc.before_run(thread, fx.cwd(), &run).await;
        write(&fx.repo, file, thread.as_str());
        fx.svc.after_run(thread, fx.cwd(), &run);
        fx.svc.settled(thread).await;
    }
    let hold = git_probe::hold(&fx.repo, "");
    let mine = ask(&fx, &fx.thread, Some("run-1"), None);
    let theirs = ask(&fx, &other, Some("run-1"), None);
    let unscoped = [
        ask(&fx, &fx.thread, None, None),
        ask(&fx, &fx.thread, None, None),
    ];
    // Every one of them reads for itself.
    until(|| hold.reached() == 4).await;
    hold.open();
    let (mine, theirs) = (mine.await.unwrap(), theirs.await.unwrap());
    assert_eq!(paths(&mine), vec![("a.txt".into(), "change".into())]);
    assert_eq!(paths(&theirs), vec![("b.txt".into(), "change".into())]);
    // A patch is served only from a range its own thread was given.
    let issued = |thread: &ThreadId, list: &DiffList, path: &str| {
        let (from, to) = (list.from.as_deref().unwrap(), list.to.as_deref().unwrap());
        fx.svc
            .issued_mode(thread, from, to, &[path.to_owned()])
            .is_some()
    };
    assert!(issued(&fx.thread, &mine, "a.txt") && issued(&other, &theirs, "b.txt"));
    assert!(!issued(&other, &mine, "a.txt") && !issued(&fx.thread, &theirs, "b.txt"));
    for list in unscoped {
        assert_eq!(list.await.unwrap().state, DiffListState::Ready);
    }
}

#[tokio::test]
async fn restore_safety_is_read_only_for_a_list_without_a_run() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let safety = || fx.svc.safety_count.load(Ordering::SeqCst);
    let count = || git_probe::started(&fx.repo).len();
    let before = count();
    let scoped = ask(&fx, &fx.thread, Some("run-1"), None).await.unwrap();
    let one = count() - before;
    let whole = ask(&fx, &fx.thread, None, None).await.unwrap();
    println!(
        "git processes: finished run list {one}, list without a run {}",
        count() - before - one
    );
    assert_eq!(paths(&scoped), paths(&whole));
    assert_eq!(whole.restore_safety.map(|s| s.external_edit_count), Some(0));
    assert_eq!(scoped.restore_safety, None);
    assert_eq!(safety(), 1, "only the list without a run reads it");
}

#[tokio::test]
async fn a_list_finds_its_turn_start_once() {
    let fx = Fixture::new();
    active_turn(&fx).await;
    let before = git_probe::started(&fx.repo).len();
    let list = ask(&fx, &fx.thread, Some("run-2"), Some("run-2"))
        .await
        .unwrap();
    assert_eq!(list.state, DiffListState::Ready, "{list:?}");
    let started = git_probe::started(&fx.repo).split_off(before);
    println!("git processes: running turn list {}", started.len());
    let starts = started
        .iter()
        .filter(|line| line.contains("--no-walk=unsorted --format=%H %P"))
        .count();
    assert_eq!(starts, 1, "{started:#?}");
}

#[tokio::test]
async fn checkpoint_git_takes_no_optional_locks() {
    let fx = Fixture::new();
    let show = "alias.locks=!printf %s \"$GIT_OPTIONAL_LOCKS\"";
    let out = Git::new(&fx.repo, ["-c", show, "locks"])
        .run()
        .await
        .unwrap();
    assert_eq!(out.text(), "0");
}

/// Another thread that works in the same folder, with its run under way.
async fn neighbour(fx: &Fixture, id: &str) -> ThreadId {
    let thread = ThreadId::new(id);
    std::fs::create_dir_all(fx.data.join("threads").join(id)).unwrap();
    fx.svc
        .before_run(&thread, fx.cwd(), &RunId::new("other-1"))
        .await;
    write(&fx.repo, "c.txt", "from the neighbour\n");
    thread
}

/// Holds a live capture of `fx.thread` in its last step, with a live list of `thread` waiting for the
/// folder behind it. Answers the hold and both requests.
async fn capture_with_one_waiting(
    fx: &Fixture,
    thread: &ThreadId,
    run: &str,
) -> (git_probe::Hold, [tokio::task::JoinHandle<DiffList>; 2]) {
    let hold = git_probe::hold(&fx.repo, "/live");
    let first = ask(fx, &fx.thread, None, Some("run-2"));
    until(|| hold.reached() == 1).await;
    let waiting = ask(fx, thread, Some(run), Some(run));
    until(|| fx.svc.live_inflight.lock().unwrap().contains_key(thread)).await;
    (hold, [first, waiting])
}

#[tokio::test]
async fn a_waiting_live_list_never_costs_a_turn_its_checkpoint() {
    for shared in [false, true] {
        let fx = Fixture::new();
        active_turn(&fx).await;
        let (thread, run) = if shared {
            (neighbour(&fx, "thread-2").await, "other-1")
        } else {
            (fx.thread.clone(), "run-2")
        };
        let (hold, lists) = capture_with_one_waiting(&fx, &thread, run).await;
        // The run ends: its seal waits for the folder behind both.
        fx.svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-2"));
        hold.let_one();
        until(|| hold.reached() == 2 || fx.svc.pending_run(&fx.thread).is_none()).await;
        // The next run starts and gives a seal that still waits only its short budget.
        fx.svc.set_baseline_budget(Duration::from_millis(50));
        fx.svc
            .before_run(&fx.thread, fx.cwd(), &RunId::new("run-3"))
            .await;
        fx.svc.set_baseline_budget(LONG);
        hold.open();
        let [first, waiting] = lists;
        first.await.unwrap();
        let waiting = waiting.await.unwrap();
        let index = fx.svc.read_index_file(&fx.thread).unwrap();
        let ended = index
            .turns
            .iter()
            .find(|t| t.run_id == Some(RunId::new("run-2")))
            .unwrap();
        assert_eq!(
            (ended.status.as_str(), ended.commit.is_some()),
            ("ready", true),
            "shared {shared}: the ended turn lost its checkpoint"
        );
        // Having given way, the list is read once the seal has ended.
        assert_eq!(waiting.state, DiffListState::Ready, "shared {shared}");
    }
}

#[tokio::test]
async fn a_waiting_live_list_lets_a_run_start_go_first() {
    let fx = Fixture::new();
    active_turn(&fx).await;
    let neighbour = neighbour(&fx, "thread-2").await;
    let starting = ThreadId::new("thread-3");
    std::fs::create_dir_all(fx.data.join("threads").join(starting.as_str())).unwrap();
    let (hold, lists) = capture_with_one_waiting(&fx, &neighbour, "other-1").await;
    let start = {
        let (svc, thread, cwd) = (fx.svc.clone(), starting.clone(), fx.cwd().to_owned());
        tokio::spawn(async move { svc.before_run(&thread, &cwd, &RunId::new("new-1")).await })
    };
    let under_way = || !fx.svc.starting.lock().unwrap().is_empty();
    until(under_way).await;
    hold.let_one();
    until(|| hold.reached() == 2 || !under_way()).await;
    let overtaken = under_way();
    hold.open();
    start.await.unwrap();
    for list in lists {
        list.await.unwrap();
    }
    assert!(!overtaken, "a viewer's read ran ahead of the run start");
    let index = fx.svc.read_index_file(&starting).unwrap();
    assert!(
        index
            .turns
            .iter()
            .any(|t| t.turn == 0 && t.commit.is_some())
    );
}

#[tokio::test]
async fn restore_safety_waits_behind_a_seal_of_the_shared_folder() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let neighbour = neighbour(&fx, "thread-2").await;
    let folder = fx.svc.lock_for(&fx.repo).await;
    let held = folder.lock().await;
    let list = ask(&fx, &fx.thread, None, None);
    until(|| fx.svc.safety_count.load(Ordering::SeqCst) == 1).await;
    fx.svc
        .after_run(&neighbour, fx.cwd(), &RunId::new("other-1"));
    drop(held);
    let list = list.await.unwrap();
    assert_eq!(
        fx.svc.pending_run(&neighbour),
        None,
        "it read before the seal"
    );
    assert!(list.restore_safety.is_some(), "it gave up after the seal");
}

/// Once `list` (of run-2) read something and then waits, holding neither a place nor the folder.
async fn stepped_aside(fx: &Fixture, before: usize, list: &tokio::task::JoinHandle<DiffList>) {
    let all = LOCAL_RUN_LISTS_AT_ONCE;
    until(|| {
        let reading = git_probe::started(&fx.repo).len() > before;
        list.is_finished() || (reading && fx.svc.run_list_places.available_permits() == all)
    })
    .await;
    assert!(!list.is_finished(), "the list gave up instead of waiting");
    let folder = fx.svc.lock_for(&fx.repo).await;
    assert!(folder.try_lock().is_ok(), "it waits with the folder");
}

#[tokio::test]
async fn a_live_list_waits_out_a_neighbours_seal_and_then_reads() {
    let fx = Fixture::new();
    active_turn(&fx).await;
    let neighbour = neighbour(&fx, "thread-2").await;
    // The neighbour's seal is pending and cannot go on yet.
    let of_neighbour = fx.svc.thread_lock(&neighbour);
    let held = of_neighbour.lock().await;
    fx.svc
        .after_run(&neighbour, fx.cwd(), &RunId::new("other-1"));
    let before = git_probe::started(&fx.repo).len();
    let list = ask(&fx, &fx.thread, Some("run-2"), Some("run-2"));
    stepped_aside(&fx, before, &list).await;
    drop(held);
    assert_eq!(list.await.unwrap().state, DiffListState::Ready);
    assert_eq!(fx.svc.pending_run(&neighbour), None);
    let captures = fx.svc.live_capture_count.load(Ordering::SeqCst);
    assert_eq!(captures, 1, "one read is enough after the seal");

    // A seal that does not end in time leaves the list waiting.
    let held = of_neighbour.lock().await;
    fx.svc
        .after_run(&neighbour, fx.cwd(), &RunId::new("other-1"));
    fx.svc.set_baseline_budget(Duration::from_millis(50));
    let list = ask(&fx, &fx.thread, Some("run-2"), Some("run-2"));
    assert_eq!(
        list.await.unwrap().state,
        DiffListState::WaitingForCheckpoint
    );
    drop(held);
    fx.svc.settled(&neighbour).await;
}

#[tokio::test]
async fn a_live_list_waits_out_a_run_start_and_then_reads() {
    let fx = Fixture::new();
    active_turn(&fx).await;
    let starting = ThreadId::new("thread-3");
    std::fs::create_dir_all(fx.data.join("threads").join(starting.as_str())).unwrap();
    let (entered, release) = fx.svc.arm_start_pause();
    let start = {
        let (svc, cwd) = (fx.svc.clone(), fx.cwd().to_owned());
        tokio::spawn(async move { svc.before_run(&starting, &cwd, &RunId::new("new-1")).await })
    };
    entered.await.unwrap();
    let before = git_probe::started(&fx.repo).len();
    let list = ask(&fx, &fx.thread, Some("run-2"), Some("run-2"));
    stepped_aside(&fx, before, &list).await;
    release.send(()).unwrap();
    assert_eq!(list.await.unwrap().state, DiffListState::Ready);
    start.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_seal_through_another_path_to_the_folder_goes_first() {
    let fx = Fixture::new();
    active_turn(&fx).await;
    let neighbour = neighbour(&fx, "thread-2").await;
    let alias = fx._dir.path().join("alias");
    std::os::unix::fs::symlink(&fx.repo, &alias).unwrap();
    let folder = fx.svc.lock_for(&fx.repo).await;
    let held = folder.lock().await;
    let hold = git_probe::hold(&fx.repo, "/live");
    let list = ask(&fx, &fx.thread, Some("run-2"), Some("run-2"));
    let key = std::fs::canonicalize(&fx.repo).unwrap();
    until(|| {
        let turns = fx.svc.viewer_turns.lock().unwrap();
        turns.get(&key).is_some_and(|turn| turn.try_lock().is_err())
    })
    .await;
    fx.svc
        .after_run(&neighbour, alias.to_str().unwrap(), &RunId::new("other-1"));
    // The seal has its thread's lock: it queues for the folder behind the list.
    let of_neighbour = fx.svc.thread_lock(&neighbour);
    until(|| of_neighbour.try_lock().is_err()).await;
    drop(held);
    until(|| hold.reached() == 1 || fx.svc.pending_run(&neighbour).is_none()).await;
    let overtaken = fx.svc.pending_run(&neighbour).is_some();
    hold.open();
    assert_eq!(list.await.unwrap().state, DiffListState::Ready);
    fx.svc.settled(&neighbour).await;
    assert!(!overtaken, "the list read ahead of the neighbour's seal");
}

#[tokio::test]
async fn slow_lists_of_other_machines_do_not_hold_up_a_local_one() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let hold = git_probe::hold(&fx.repo, "");
    let peer = |run: &str| ask_as(ListCaller::Peer, &fx, &fx.thread, Some(run), None);
    let mut peers: Vec<_> = ["p0", "p1", "p2", "p3"].map(peer).into();
    until(|| hold.reached() == 4).await;
    // One more waits for a place; this machine asks for the same list and another one.
    peers.push(peer("run-1"));
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    let local = [
        ask(&fx, &fx.thread, Some("run-1"), None),
        ask(&fx, &fx.thread, Some("p0"), None),
    ];
    let served = async {
        while hold.reached() < 6 {
            tokio::task::yield_now().await;
        }
    };
    let served = tokio::time::timeout(Duration::from_secs(10), served).await;
    let reached = hold.reached();
    hold.open();
    for list in peers.into_iter().chain(local) {
        list.await.unwrap();
    }
    assert!(
        served.is_ok(),
        "peers hold up local lists: {reached} of 6 read"
    );
    assert_eq!(reached, 6, "peers read more than four at once");
}

#[tokio::test]
async fn callers_that_leave_cannot_start_more_lists_than_the_limit() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    let lists = || {
        let started = git_probe::started(&fx.repo);
        let first = "rev-parse --is-inside-work-tree";
        started.iter().filter(|line| *line == first).count()
    };
    let callers = |run: &str| {
        let caller = ListCaller::Peer;
        let key = RunListKey {
            caller,
            ..key(&fx, &fx.thread, run, None)
        };
        fx.svc.run_lists.callers(&key)
    };
    let before = lists();
    let hold = git_probe::hold(&fx.repo, "");
    for round in 0..3 {
        let runs: Vec<String> = (0..4).map(|n| format!("asked-{round}-{n}")).collect();
        let asked: Vec<_> = runs
            .iter()
            .map(|run| ask_as(ListCaller::Peer, &fx, &fx.thread, Some(run.as_str()), None))
            .collect();
        until(|| runs.iter().all(|run| callers(run) == 1)).await;
        for list in asked {
            list.abort();
            assert!(list.await.unwrap_err().is_cancelled());
        }
    }
    hold.open();
    // One more list is served once the abandoned ones are done.
    let list = ask_as(ListCaller::Peer, &fx, &fx.thread, Some("run-1"), None)
        .await
        .unwrap();
    assert_eq!(list.state, DiffListState::Ready);
    until(|| (0..4).all(|n| callers(&format!("asked-0-{n}")) == 0)).await;
    let started = lists() - before - 1;
    assert_eq!(started, 4, "abandoned requests started {started} lists");
}

#[tokio::test]
async fn a_run_list_carries_no_undo_state() {
    let fx = Fixture::new();
    fx.run_turn("run-1", |repo| write(repo, "a.txt", "turn1\n"))
        .await;
    fx.svc
        .restore_checkpoint(&fx.thread, fx.cwd(), 0)
        .await
        .expect("restore to the start");
    let whole = ask(&fx, &fx.thread, None, None).await.unwrap();
    assert_eq!(whole.has_undo, Some(true));
    let scoped = ask(&fx, &fx.thread, Some("run-1"), None).await.unwrap();
    assert_eq!(
        (scoped.has_undo, scoped.redo_id, scoped.redo_phase),
        (None, None, None)
    );
}
