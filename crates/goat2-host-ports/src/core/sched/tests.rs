#[tokio::test]
async fn hard_pressure_holds_first_run_and_resumes_parked_work() {
    let sched = Scheduler::new(None, 1);
    let running = sched.acquire(Priority::Human).await.unwrap();
    running.turn_accepted();
    let parked = running.slot().park();
    assert!(sched.set_pressure(Level::Critical, true));
    let mut first = sched.acquire_for(Priority::Human, ThreadId::from("first"));
    assert!(first.try_recv().is_err());
    assert_eq!(
        sched.admission().held_by_pressure,
        vec![ThreadId::from("first")]
    );
    parked.resume().await;
    assert!(first.try_recv().is_err());
    assert!(sched.set_pressure(Level::Ok, false));
    let _first = first.try_recv().expect("released on recovery");
    assert!(sched.admission().held_by_pressure.is_empty());
}

#[tokio::test]
async fn hard_pressure_and_maintenance_holds_are_independent() {
    let sched = Scheduler::new(None, 1);
    let hold = sched.hold_new_runs();
    let mut first = sched.acquire_for(Priority::Human, ThreadId::from("first"));
    assert!(sched.admission().held_by_pressure.is_empty());
    assert!(sched.set_pressure(Level::Ok, true));
    assert!(!sched.set_pressure(Level::Ok, true));
    assert_eq!(
        sched.admission().held_by_pressure,
        vec![ThreadId::from("first")]
    );
    drop(hold);
    assert_eq!(
        sched.admission().held_by_pressure,
        vec![ThreadId::from("first")]
    );
    assert!(first.try_recv().is_err());
    assert!(sched.set_pressure(Level::Ok, false));
    assert!(first.try_recv().is_ok());
}

#[tokio::test]
async fn hard_pressure_names_waiters_even_at_capacity() {
    let sched = Scheduler::new(Some(1), 1);
    let running = sched.acquire(Priority::Human).await.unwrap();
    running.turn_accepted();
    let mut waiting = sched.acquire_for(Priority::Human, ThreadId::from("waiting"));
    assert!(sched.admission().held_by_pressure.is_empty());
    assert!(sched.set_pressure(Level::Critical, true));
    assert_eq!(
        sched.admission().held_by_pressure,
        vec![ThreadId::from("waiting")]
    );
    assert!(waiting.try_recv().is_err());
    assert!(sched.set_pressure(Level::Ok, false));
    assert!(sched.admission().held_by_pressure.is_empty());
    drop(running);
    assert!(waiting.try_recv().is_ok());
}

#[tokio::test]
async fn a_hold_queues_new_runs_and_releases_them_in_order_when_dropped() {
    let sched = Scheduler::new(None, 2);
    let running = sched
        .acquire(Priority::Human)
        .await
        .expect("first run admitted");
    let hold = sched.hold_new_runs();
    assert!(!sched.admits_new_run(Priority::Human));
    let mut queued = sched.acquire(Priority::Human);
    assert!(
        queued.try_recv().is_err(),
        "a new run waits while admission is held"
    );
    assert_eq!(sched.running(), 1, "running work goes on");
    drop(running);
    assert!(
        queued.try_recv().is_err(),
        "a freed slot does not lift the hold"
    );
    drop(hold);
    assert!(
        queued.try_recv().is_ok(),
        "the queued run starts when the hold drops"
    );
}

use super::*;

#[tokio::test]
async fn active_run_watch_counts_parked_runs_until_the_permit_ends() {
    let sched = Scheduler::new(Some(1), 1);
    let active = sched.watch_active();
    assert_eq!(*active.borrow(), 0);
    let permit = sched.acquire(Priority::Human).await.unwrap();
    assert_eq!(*active.borrow(), 1);
    let parked = permit.slot().park();
    assert_eq!(sched.running(), 0);
    assert_eq!(*active.borrow(), 1);
    drop(permit);
    assert_eq!(*active.borrow(), 0);
    parked.resume().await;
    assert_eq!(*active.borrow(), 0);
}

#[tokio::test]
async fn grants_up_to_max_then_queues_by_priority() {
    let sched = Scheduler::new(Some(2), 2);
    let a = sched.acquire(Priority::Background).await.unwrap();
    let _b = sched.acquire(Priority::Background).await.unwrap();
    let mut bg = sched.acquire(Priority::Background);
    let mut child = sched.acquire(Priority::Child);
    let mut human = sched.acquire(Priority::Human);
    assert_eq!(sched.running(), 2);
    assert_eq!(sched.waiting(), 3);
    drop(a);
    let human_permit = human.try_recv().expect("human first");
    assert!(child.try_recv().is_err() && bg.try_recv().is_err());
    drop(human_permit);
    let _child_permit = child.try_recv().expect("child next");
    assert!(bg.try_recv().is_err());
}

#[tokio::test]
async fn a_withdrawn_request_leaves_the_queue_and_wakes_the_feed_at_once() {
    let sched = Scheduler::new(None, 1);
    sched.set_level(Level::Critical);
    // G15: the one critical slot is taken, so the next new run waits.
    let _slot = sched
        .acquire(Priority::Human)
        .try_recv()
        .expect("one new run while critical");
    let t = ThreadId::from("t");
    let _held = sched.acquire_for(Priority::Human, t.clone());
    assert_eq!(sched.admission().held_by_pressure, vec![t.clone()]);
    let mut feed = sched.watch();
    feed.borrow_and_update();
    // The receiver is still alive (the actor's wait task is only aborted): without
    // withdraw the waiter stays listed until the next reading.
    sched.withdraw(&t);
    assert!(feed.has_changed().unwrap(), "the status feed wakes");
    let admission = sched.admission();
    assert_eq!(admission.waiting, 0);
    assert!(admission.held_by_pressure.is_empty());
    // Another thread's request is untouched.
    let _other = sched.acquire_for(Priority::Human, ThreadId::from("u"));
    sched.withdraw(&t);
    assert_eq!(sched.admission().waiting, 1);
}

#[tokio::test]
async fn admits_new_run_follows_the_cap_the_level_and_waiters() {
    let sched = Scheduler::new(Some(1), 1);
    assert!(sched.admits_new_run(Priority::Human));
    let first = sched.acquire(Priority::Human).await.unwrap();
    assert!(
        !sched.admits_new_run(Priority::Human),
        "the fixed cap is full"
    );
    drop(first);
    assert!(sched.admits_new_run(Priority::Human));
    sched.set_level(Level::Critical);
    // G15: critical pressure keeps one slot for a new run.
    assert!(
        sched.admits_new_run(Priority::Human),
        "the critical slot is free"
    );
    let held = sched
        .acquire(Priority::Human)
        .try_recv()
        .expect("one new run while critical");
    assert!(
        !sched.admits_new_run(Priority::Human),
        "the critical slot is taken"
    );
    drop(held);
    assert!(sched.admits_new_run(Priority::Background));
    sched.set_level(Level::Elevated);
    assert!(sched.admits_new_run(Priority::Human));
}

#[tokio::test]
async fn critical_pressure_admits_one_new_run_and_never_holds_a_run_taking_its_slot_back() {
    let sched = Scheduler::new(None, 1);
    let permit = sched.acquire(Priority::Human).await.unwrap();
    let parked = permit.slot().park();
    assert_eq!(sched.running(), 0);
    sched.set_level(Level::Critical);
    // G15: the first new run takes the critical slot; the second waits for it.
    let first = sched
        .acquire_for(Priority::Human, ThreadId::from("s"))
        .try_recv()
        .expect("one new run while critical");
    let mut new_run = sched.acquire_for(Priority::Human, ThreadId::from("t"));
    assert!(
        new_run.try_recv().is_err(),
        "a second new run waits while critical"
    );
    assert_eq!(
        sched.admission().held_by_pressure,
        vec![ThreadId::from("t")]
    );
    // The parked run resumes at once: it is running work.
    tokio::time::timeout(Duration::from_secs(1), parked.resume())
        .await
        .expect("the resumption is not held by pressure");
    assert_eq!(sched.running(), 2);
    assert!(
        new_run.try_recv().is_err(),
        "a resumption is not the critical slot"
    );
    sched.set_level(Level::Elevated);
    let _second = new_run.try_recv().expect("elevated admits");
    assert_eq!(sched.running(), 3);
    assert!(sched.admission().held_by_pressure.is_empty());
    drop(first);
    drop(permit);
}

#[tokio::test]
async fn critical_pressure_admits_one_new_run_at_a_time() {
    let sched = Scheduler::new(None, 1);
    sched.set_level(Level::Critical);
    let first = sched
        .acquire_for(Priority::Human, ThreadId::from("a"))
        .try_recv()
        .expect("nothing running: one new run is admitted");
    let mut second = sched.acquire_for(Priority::Human, ThreadId::from("b"));
    let mut third = sched.acquire_for(Priority::Human, ThreadId::from("c"));
    assert!(second.try_recv().is_err() && third.try_recv().is_err());
    assert_eq!(
        sched.admission().held_by_pressure,
        vec![ThreadId::from("b"), ThreadId::from("c")],
        "the waiting threads are named"
    );
    // The slot holder's turn is accepted (v1: its start effect settles): the next waiter
    // takes the slot while the first keeps running, the one after still waits.
    first.turn_accepted();
    let second = second
        .try_recv()
        .expect("admitted when the first's turn is accepted");
    assert!(third.try_recv().is_err());
    assert_eq!(sched.running(), 2, "the first run keeps its run slot");
    // A second acceptance of the same run frees nothing more, and the first run ending
    // does not free the slot the second holds.
    first.turn_accepted();
    drop(first);
    assert!(third.try_recv().is_err());
    assert_eq!(sched.running(), 1);
    // Pressure drops: everything waiting is admitted.
    sched.set_level(Level::Ok);
    let _third = third.try_recv().expect("admitted when pressure drops");
    assert_eq!(sched.running(), 2);
    drop(second);
}

#[tokio::test]
async fn a_start_that_ends_before_its_turn_is_accepted_frees_the_critical_slot() {
    // Declined, refused, failed, stopped or fenced: the actor drops the permit.
    let sched = Scheduler::new(None, 1);
    sched.set_level(Level::Critical);
    let first = sched
        .acquire_for(Priority::Human, ThreadId::from("a"))
        .try_recv()
        .expect("one new run while critical");
    let mut second = sched.acquire_for(Priority::Human, ThreadId::from("b"));
    assert!(second.try_recv().is_err());
    drop(first);
    let second = second.try_recv().expect("the slot is free again");
    assert_eq!(sched.running(), 1);
    // An accepted turn's later end does not release the critical slot a second time.
    second.turn_accepted();
    let third = sched
        .acquire_for(Priority::Human, ThreadId::from("c"))
        .try_recv()
        .expect("the slot is free after the acceptance");
    let mut fourth = sched.acquire_for(Priority::Human, ThreadId::from("d"));
    drop(second);
    assert!(fourth.try_recv().is_err(), "the third still starts");
    drop(third);
    let _fourth = fourth.try_recv().expect("then the fourth");
}

#[tokio::test]
async fn the_slot_an_accepted_turn_frees_goes_to_a_waiting_person_before_a_child() {
    let sched = Scheduler::new(None, 1);
    sched.set_level(Level::Critical);
    let holder = sched
        .acquire_for(Priority::Human, ThreadId::from("holder"))
        .try_recv()
        .expect("one new run while critical");
    let mut child = sched.acquire_for(Priority::Child, ThreadId::from("child"));
    let mut person = sched.acquire_for(Priority::Human, ThreadId::from("person"));
    assert!(child.try_recv().is_err() && person.try_recv().is_err());
    holder.turn_accepted();
    let person_run = person.try_recv().expect("the waiting person goes first");
    assert!(
        child.try_recv().is_err(),
        "the child waits behind the person"
    );
    person_run.turn_accepted();
    let _child = child.try_recv().expect("then the child");
    assert_eq!(sched.running(), 3);
    drop(holder);
}

#[tokio::test]
async fn runs_already_running_do_not_hold_the_critical_slot() {
    // v1 counted only starts against its critical start lane, never turns already running.
    let sched = Scheduler::new(None, 1);
    let a = sched.acquire(Priority::Background).await.unwrap();
    let b = sched.acquire(Priority::Child).await.unwrap();
    a.turn_accepted();
    b.turn_accepted();
    sched.set_level(Level::Critical);
    let _person = sched
        .acquire_for(Priority::Human, ThreadId::from("p"))
        .try_recv()
        .expect("a person's run starts beside work already running");
    assert_eq!(sched.running(), 3);
    let mut next = sched.acquire_for(Priority::Human, ThreadId::from("q"));
    assert!(next.try_recv().is_err());
}

#[tokio::test]
async fn a_start_admitted_before_the_host_turned_critical_still_holds_the_slot() {
    // v1 EffectExecutionFences.ts:109-113 @916b5ccc1b2: under the reduced (critical) start
    // capacity every executing start counts, whenever it was claimed.
    let sched = Scheduler::new(None, 1);
    let early = sched
        .acquire_for(Priority::Human, ThreadId::from("early"))
        .try_recv()
        .expect("not critical: admitted");
    sched.set_level(Level::Critical);
    let mut next = sched.acquire_for(Priority::Human, ThreadId::from("next"));
    assert!(
        next.try_recv().is_err(),
        "the earlier start is still starting"
    );
    assert_eq!(
        sched.admission().held_by_pressure,
        vec![ThreadId::from("next")]
    );
    early.turn_accepted();
    let _next = next
        .try_recv()
        .expect("admitted once the early turn is accepted");
    assert_eq!(sched.running(), 2);
}

#[tokio::test]
async fn a_child_or_background_run_never_takes_the_critical_slot_ahead_of_a_waiting_person() {
    let sched = Scheduler::new(None, 1);
    sched.set_level(Level::Critical);
    let holder = sched
        .acquire(Priority::Human)
        .try_recv()
        .expect("one new run while critical");
    let mut background = sched.acquire_for(Priority::Background, ThreadId::from("bg"));
    let mut child = sched.acquire_for(Priority::Child, ThreadId::from("child"));
    // A child that has waited long enough to age past a person's class.
    let (aged_tx, mut aged) = oneshot::channel();
    sched.state.lock().unwrap().waiters.push(Waiter {
        priority: Priority::Child,
        since: Instant::now() - Duration::from_secs(31),
        tx: aged_tx,
        resume: false,
        thread: Some(ThreadId::from("aged")),
    });
    let mut person = sched.acquire_for(Priority::Human, ThreadId::from("person"));
    drop(holder);
    let person_run = person.try_recv().expect("the waiting person goes first");
    assert!(aged.try_recv().is_err() && child.try_recv().is_err());
    assert!(background.try_recv().is_err());
    // With no person waiting, a child may take the slot (v1: any start took its lane).
    drop(person_run);
    let aged_run = aged.try_recv().expect("the oldest child next");
    assert!(child.try_recv().is_err() && background.try_recv().is_err());
    drop(aged_run);
    let _child = child.try_recv().expect("then the child");
    assert!(background.try_recv().is_err());
}

#[tokio::test]
async fn parking_lends_the_critical_slot_to_the_child() {
    let sched = Scheduler::new(None, 1);
    sched.set_level(Level::Critical);
    let parent = sched
        .acquire(Priority::Human)
        .try_recv()
        .expect("one new run while critical");
    let parked = parent.slot().park();
    let child = tokio::time::timeout(Duration::from_secs(1), sched.acquire(Priority::Child))
        .await
        .expect("the parked parent lends the critical slot")
        .unwrap();
    // The parent takes its slot back as running work, beside the child's critical slot.
    tokio::time::timeout(Duration::from_secs(1), parked.resume())
        .await
        .expect("not held by pressure");
    assert_eq!(sched.running(), 2);
    let mut next = sched.acquire(Priority::Human);
    assert!(
        next.try_recv().is_err(),
        "the child holds the critical slot"
    );
    drop(child);
    let _next = next.try_recv().expect("free again when the child ends");
    drop(parent);
}

#[tokio::test]
async fn dropped_waiter_passes_the_slot_on() {
    let sched = Scheduler::new(Some(1), 1);
    let a = sched.acquire(Priority::Human).await.unwrap();
    let gone = sched.acquire(Priority::Human);
    let mut next = sched.acquire(Priority::Background);
    drop(gone);
    drop(a);
    let _permit = next.try_recv().expect("slot passed on");
    assert_eq!(sched.running(), 1);
}

#[tokio::test]
async fn parking_is_owned_by_the_run_and_counts_once() {
    let sched = Scheduler::new(Some(1), 1);
    let permit = sched.acquire(Priority::Human).await.unwrap();
    let slot = permit.slot();
    // Two waits of the same run park it once.
    let a = slot.park();
    let b = slot.park();
    assert_eq!(sched.running(), 0);
    let child = sched.acquire(Priority::Child).await.unwrap();
    assert_eq!(sched.running(), 1);
    // The first wait to finish takes the slot back before it returns, even though the
    // other wait is still parked: it waits for capacity, the child holds the only slot.
    let resume_a = tokio::spawn(a.resume());
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!resume_a.is_finished());
    drop(child);
    resume_a.await.unwrap();
    assert_eq!(sched.running(), 1);
    // The second wait finishing finds the slot held and changes nothing.
    b.resume().await;
    assert_eq!(sched.running(), 1);
    // A new wait while the run holds the slot and no other wait is parked lends it again.
    let c = slot.park();
    assert_eq!(sched.running(), 0);
    c.resume().await;
    assert_eq!(sched.running(), 1);
    // Finishing the run releases exactly once.
    drop(permit);
    assert_eq!(sched.running(), 0);
}

#[tokio::test]
async fn a_wait_started_after_a_resume_lends_the_slot_again() {
    // park a, park b, resume a (takes the slot back), park c: the run is blocked on b and c,
    // so its slot must be free for a child.
    let sched = Scheduler::new(Some(1), 1);
    let permit = sched.acquire(Priority::Human).await.unwrap();
    let slot = permit.slot();
    let a = slot.park();
    let b = slot.park();
    a.resume().await;
    assert_eq!(sched.running(), 1);
    let c = slot.park();
    assert_eq!(sched.running(), 0, "the new wait lends the slot");
    let child = tokio::time::timeout(Duration::from_secs(1), sched.acquire(Priority::Child))
        .await
        .expect("a child gets the slot")
        .unwrap();
    drop(child);
    b.resume().await;
    c.resume().await;
    assert_eq!(sched.running(), 1);
    drop(permit);
    assert_eq!(sched.running(), 0);
}

#[tokio::test]
async fn concurrent_resumptions_of_one_run_share_one_acquisition() {
    // Two runs, one slot each, both parked with two waits; two children take the slots.
    let sched = Scheduler::new(Some(2), 1);
    let p1 = sched.acquire(Priority::Human).await.unwrap();
    let p2 = sched.acquire(Priority::Human).await.unwrap();
    let (w1a, w1b) = (p1.slot().park(), p1.slot().park());
    let (w2a, w2b) = (p2.slot().park(), p2.slot().park());
    let c1 = sched.acquire(Priority::Child).await.unwrap();
    let c2 = sched.acquire(Priority::Child).await.unwrap();
    assert_eq!(sched.running(), 2);
    // All four resumptions start at once; only one acquisition per run may queue.
    let resumes: Vec<_> = [w1a, w1b, w2a, w2b]
        .into_iter()
        .map(|w| tokio::spawn(w.resume()))
        .collect();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(sched.waiting(), 2, "one queued acquisition per run");
    drop(c1);
    drop(c2);
    for r in resumes {
        tokio::time::timeout(Duration::from_secs(2), r)
            .await
            .expect("no deadlock")
            .unwrap();
    }
    assert_eq!(sched.running(), 2);
    drop(p1);
    drop(p2);
    assert_eq!(sched.running(), 0);
}

#[tokio::test]
async fn a_run_finishing_while_parked_does_not_release_twice() {
    let sched = Scheduler::new(Some(2), 1);
    let permit = sched.acquire(Priority::Human).await.unwrap();
    let parked = permit.slot().park();
    assert_eq!(sched.running(), 0);
    drop(permit);
    parked.resume().await;
    assert_eq!(sched.running(), 0);
}

#[tokio::test]
async fn a_cancelled_reacquisition_leaves_no_resumption_waiting() {
    // The run is parked by two waits; a child holds the only slot. The first resumption
    // starts acquiring and is cancelled (its MCP call dropped) while the child still runs.
    let sched = Scheduler::new(Some(1), 1);
    let permit = sched.acquire(Priority::Human).await.unwrap();
    let (a, b) = (permit.slot().park(), permit.slot().park());
    let child = sched.acquire(Priority::Child).await.unwrap();
    let cancelled = tokio::spawn(a.resume());
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!cancelled.is_finished());
    cancelled.abort();
    let _ = cancelled.await;
    // The other resumption still gets the run its slot once the child ends.
    let resume_b = tokio::spawn(b.resume());
    drop(child);
    tokio::time::timeout(Duration::from_secs(2), resume_b)
        .await
        .expect("the second resumption is not left waiting")
        .unwrap();
    assert_eq!(sched.running(), 1);
    drop(permit);
    assert_eq!(sched.running(), 0);
}

/// Poll a future once with the calling task's waker.
async fn poll_once<F: std::future::Future + Unpin>(f: &mut F) -> std::task::Poll<F::Output> {
    std::future::poll_fn(|cx| std::task::Poll::Ready(std::pin::Pin::new(&mut *f).poll(cx))).await
}

#[tokio::test]
async fn a_cancelled_reacquisition_wakes_a_waiting_resumption_when_the_run_ends_first() {
    // The run is parked by two waits; a child holds the only slot. Resumption a starts
    // acquiring, b waits on a's acquisition, then a's call is dropped. The run and the child
    // end before the background task a's cancellation spawned is first polled (this test
    // never yields until then), so that task sees the run finished and returns: b must
    // already have been woken by the cancellation itself.
    let sched = Scheduler::new(Some(1), 1);
    let permit = sched.acquire(Priority::Human).await.unwrap();
    let (a, b) = (permit.slot().park(), permit.slot().park());
    let child = sched.acquire(Priority::Child).await.unwrap();
    let mut resume_a = Box::pin(a.resume());
    assert!(poll_once(&mut resume_a).await.is_pending(), "a queues");
    assert_eq!(sched.waiting(), 1);
    let mut resume_b = Box::pin(b.resume());
    assert!(poll_once(&mut resume_b).await.is_pending(), "b waits on a");
    assert_eq!(sched.waiting(), 1, "b shares a's acquisition");
    drop(resume_a);
    drop(permit);
    drop(child);
    assert_eq!(sched.running(), 0);
    // Hang guard only: b returns at its next poll.
    tokio::time::timeout(Duration::from_secs(2), resume_b)
        .await
        .expect("the waiting resumption returns once the run has ended");
    assert_eq!(sched.running(), 0);
}

#[test]
fn aging_moves_waiters_up() {
    let now = Instant::now();
    let (tx, _rx) = oneshot::channel();
    let old = Waiter {
        priority: Priority::Background,
        since: now - Duration::from_secs(31),
        tx,
        resume: false,
        thread: None,
    };
    assert_eq!(effective(&old, now), Priority::Human as i32);
}
