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
    let (svc, thread, cwd) = (fx.svc.clone(), thread.clone(), fx.cwd().to_owned());
    let (run, active) = (run.map(RunId::new), active.map(RunId::new));
    tokio::spawn(async move {
        svc.diff_list_with(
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
