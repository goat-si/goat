// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

/// P1-03.7 (c) review P2: thousands of finished runs asking for apps (with Always allow and
/// revokes among them) keep a bounded desk view (it used to keep every run start and request).
#[tokio::test]
async fn a_long_thread_keeps_the_desk_view_bounded() {
    use crate::store::ThreadStore;
    use crate::test_store::created;
    let dir = tempfile::tempdir().unwrap();
    let (_host, counting, desk) = counted_desk(dir.path());
    let t = ThreadId::new("thr_desk_bounded");
    counting.create(&t, created()).unwrap();
    for chunk in 0..12 {
        let mut events = Vec::new();
        for n in chunk * 250..(chunk + 1) * 250 {
            let outcome = if n % 50 == 0 {
                RequestOutcome::AcceptForSession
            } else {
                RequestOutcome::Accept
            };
            events.extend(app_run(&t, n, APPS[n % APPS.len()], outcome));
        }
        counting.append(&t, events).unwrap();
        let app = APPS[chunk % APPS.len()];
        if desk.always_allowed(&t, app).await {
            desk.revoke(&t, app).unwrap();
        }
    }
    let (held, room) = desk.views.retained(&t);
    assert!(
        held <= 2 * crate::gate_log::COMPACT_AT && room <= 4 * crate::gate_log::COMPACT_AT,
        "the desk view holds {held} entries in room for {room} after 3,000 runs"
    );
}

/// Review P2: Always allow for thousands of distinct apps (some revoked) is more state than a
/// desk view may keep; the view stays within [crate::gate_log::MAX_HELD] between calls and
/// every answer is the whole log's.
#[tokio::test]
async fn a_desk_view_with_thousands_of_apps_stays_bounded_and_answers_as_the_whole_log() {
    use crate::store::ThreadStore;
    use crate::test_store::created;
    let dir = tempfile::tempdir().unwrap();
    let (_host, counting, desk) = counted_desk(dir.path());
    let t = ThreadId::new("thr_desk_apps");
    counting.create(&t, created()).unwrap();
    let app = |n: usize| format!("com.example.app{n}");
    for chunk in 0..12 {
        let mut events = Vec::new();
        for n in chunk * 250..(chunk + 1) * 250 {
            events.extend(app_run(&t, n, &app(n), RequestOutcome::AcceptForSession));
        }
        counting.append(&t, events).unwrap();
        desk.revoke(&t, &app(chunk * 250)).unwrap();
        let (held, room) = desk.views.retained(&t);
        assert!(
            held <= crate::gate_log::MAX_HELD && room <= 2 * crate::gate_log::MAX_HELD,
            "after {} runs the desk view holds {held} entries in room for {room}",
            (chunk + 1) * 250
        );
    }
    let whole = counting.read_after(&t, 0).unwrap();
    let events = || whole.iter().map(|l| &l.event);
    let listed = desk.always_allowed_apps(&t).unwrap();
    assert_eq!(listed, always_allowed_apps_in(events(), &t));
    assert_eq!(listed.len(), 256, "the list keeps C5-47's bound");
    for n in [0, 1, 250, 251, 2_999] {
        assert_eq!(
            desk.always_allowed(&t, &app(n)).await,
            always_allowed_in(events(), &t, &app(n)),
            "{}",
            app(n)
        );
    }
    assert!(!desk.always_allowed(&t, &app(250)).await, "revoked");
    assert!(desk.always_allowed(&t, &app(251)).await);
    let (held, _) = desk.views.retained(&t);
    assert!(held <= crate::gate_log::MAX_HELD);
}

/// The compacted desk view answers as the whole log: the apps list, each app's Always allow,
/// the live run's answers and the next revoke's attempt number.
#[tokio::test]
async fn a_compacted_desk_view_decides_as_the_whole_log() {
    use crate::store::ThreadStore;
    use crate::test_store::created;
    let dir = tempfile::tempdir().unwrap();
    let (_host, counting, desk) = counted_desk(dir.path());
    let t = ThreadId::new("thr_desk_same");
    counting.create(&t, created()).unwrap();
    let mut n = 0usize;
    let mut runs = |count: usize, outcome: &dyn Fn(usize) -> (usize, RequestOutcome)| {
        let mut events = Vec::new();
        for _ in 0..count {
            let (app, result) = outcome(n);
            events.extend(app_run(&t, n, APPS[app], result));
            n += 1;
        }
        events
    };
    // Keynote: allowed, revoked, allowed again; Pages: allowed; Numbers: allowed then revoked.
    counting
        .append(&t, runs(1, &|_| (0, RequestOutcome::AcceptForSession)))
        .unwrap();
    counting
        .append(&t, runs(1, &|_| (1, RequestOutcome::AcceptForSession)))
        .unwrap();
    counting
        .append(&t, runs(1, &|_| (2, RequestOutcome::AcceptForSession)))
        .unwrap();
    desk.revoke(&t, APPS[0]).unwrap();
    desk.revoke(&t, APPS[2]).unwrap();
    for _ in 0..4 {
        let events = runs(300, &|n| {
            (
                n % APPS.len(),
                if n % 2 == 0 {
                    RequestOutcome::Accept
                } else {
                    RequestOutcome::Decline
                },
            )
        });
        counting.append(&t, events).unwrap();
        let _ = desk.always_allowed(&t, APPS[3]).await;
    }
    counting
        .append(&t, runs(1, &|_| (0, RequestOutcome::AcceptForSession)))
        .unwrap();
    let live = RunId::new("run_live");
    let denied = request_id(&t, &live, APPS[3]);
    counting
        .append(
            &t,
            vec![
                person_input("in_live"),
                run_started("run_live", "in_live"),
                opened_app(
                    denied.clone(),
                    Some("run_live"),
                    RequestOrigin::Engine,
                    APPS[3],
                ),
                resolved(denied, RequestOutcome::Decline),
            ],
        )
        .unwrap();

    let whole = counting.read_after(&t, 0).unwrap();
    let events = || whole.iter().map(|l| &l.event);
    assert_eq!(
        desk.always_allowed_apps(&t).unwrap(),
        always_allowed_apps_in(events(), &t)
    );
    assert_eq!(
        always_allowed_apps_in(events(), &t),
        vec![APPS[0].to_owned(), APPS[1].to_owned()]
    );
    for app in APPS {
        assert_eq!(
            desk.always_allowed(&t, app).await,
            always_allowed_in(events(), &t, app),
            "{app}"
        );
        let expected = match request_state_in(
            events(),
            &request_id(&t, &live, app),
            Some(&revoke_request_base(&t, app)),
            true,
        ) {
            RequestState::Decided(answer) => Some(answer),
            _ => None,
        };
        assert_eq!(desk.answer(&t, &live, app).await, expected, "{app}");
    }
    assert_eq!(desk.answer(&t, &live, APPS[3]).await, Some(AppAnswer::Deny));
    let (held, _) = desk.views.retained(&t);
    assert!(
        held < whole.len() / 4,
        "the desk view holds {held} of {} lines",
        whole.len()
    );

    // The next revoke follows the newest revoke attempt the whole log holds.
    let base = revoke_request_base(&t, APPS[0]);
    let next = events()
        .filter_map(|e| match e {
            LogEvent::RequestOpened(o) => attempt_number(&o.request_id, &base),
            _ => None,
        })
        .max()
        .map_or(0, |n| n + 1);
    desk.revoke(&t, APPS[0]).unwrap();
    let after = counting.read_after(&t, 0).unwrap();
    let written = after.iter().rev().find_map(|l| match &l.event {
        LogEvent::RequestOpened(o) if is_attempt_of(&o.request_id, &base) => {
            Some(o.request_id.clone())
        }
        _ => None,
    });
    assert_eq!(written, Some(attempt_id(&base, next)));
}

/// A host with lane A's counting store and the desk attached.
fn counted_desk(
    dir: &std::path::Path,
) -> (Host, std::sync::Arc<crate::test_store::Counting>, HostDesk) {
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    let counting = std::sync::Arc::new(crate::test_store::Counting::open(dir));
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        counting.clone(),
        std::sync::Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    let desk = HostDesk::default();
    desk.attach(&host);
    (host, counting, desk)
}

fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// P1-03.7 (c): a computer-use call (desk.answer runs on every app call in full-access mode)
/// reads the lines written since the previous call, never the whole log again.
#[tokio::test]
async fn a_repeated_desk_answer_reads_only_the_new_lines() {
    use crate::store::ThreadStore;
    use crate::test_store::{created, filler};
    let dir = tempfile::tempdir().unwrap();
    let (_host, counting, desk) = counted_desk(dir.path());
    let t = ThreadId::new("thr_desk_lines");
    let run = RunId::new("run_desk_lines");
    let app = "com.apple.TextEdit";
    counting.create(&t, created()).unwrap();
    for chunk in filler(2_000).chunks(200) {
        counting.append(&t, chunk.to_vec()).unwrap();
    }
    let ask = request_id(&t, &run, app);
    counting
        .append(
            &t,
            vec![
                opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app),
                resolved(ask, RequestOutcome::Accept),
            ],
        )
        .unwrap();
    assert_eq!(desk.answer(&t, &run, app).await, Some(AppAnswer::AllowOnce));
    for round in 0..3 {
        counting.append(&t, filler(2)).unwrap();
        counting.take_read();
        assert_eq!(desk.answer(&t, &run, app).await, Some(AppAnswer::AllowOnce));
        assert!(!desk.always_allowed(&t, app).await);
        let read = counting.take_read();
        assert!(
            read <= 16,
            "call {round} after the first read {read} log lines of a 2,000-line thread"
        );
    }
}

/// Coordinator condition for the desk view: the thread deleted and restored from a snapshot
/// without the person's Always allow between the read and the decision; the decision must come
/// from the restored log.
#[tokio::test]
async fn a_restore_between_the_desk_read_and_its_decision_is_read_again() {
    use crate::store::{LaneAStore, ThreadStore};
    use crate::test_store::{created, filler};
    let dir = tempfile::tempdir().unwrap();
    let (_host, counting, desk) = counted_desk(dir.path());
    let t = ThreadId::new("thr_desk_restore");
    let run = RunId::new("run_desk_restore");
    let app = "com.apple.Keynote";
    counting.create(&t, created()).unwrap();
    counting.append(&t, filler(20)).unwrap();
    let ask = request_id(&t, &run, app);
    counting
        .append(
            &t,
            vec![opened_app(
                ask.clone(),
                Some(run.as_str()),
                RequestOrigin::Engine,
                app,
            )],
        )
        .unwrap();
    let threads = dir.path().join("threads");
    let staged = threads.join(".restore-staging-desk");
    copy_tree(&threads.join(t.as_str()), &staged);
    counting
        .append(&t, vec![resolved(ask, RequestOutcome::AcceptForSession)])
        .unwrap();
    assert!(desk.always_allowed(&t, app).await);
    assert_eq!(
        desk.answer(&t, &run, app).await,
        Some(AppAnswer::AlwaysAllow)
    );

    let (id, staged_dir) = (t.clone(), staged.clone());
    *counting.after_read.lock().unwrap() = Some(Box::new(move |inner: &LaneAStore| {
        inner.delete(&id).unwrap();
        inner.restore_from_staged_dir(&id, &staged_dir).unwrap();
    }));
    assert!(
        !desk.always_allowed(&t, app).await,
        "an Always allow read before a restore is never used"
    );
    assert!(
        counting.after_read.lock().unwrap().is_none(),
        "the restore ran"
    );
    assert_eq!(desk.answer(&t, &run, app).await, None);
}

/// The desk view widens access only from what it read, and a revoke or a deny written after
/// its last read counts at once.
#[tokio::test]
async fn a_revoke_and_a_deny_after_the_desk_view_is_warm_count() {
    use crate::store::ThreadStore;
    use crate::test_store::{created, filler};
    let dir = tempfile::tempdir().unwrap();
    let (_host, counting, desk) = counted_desk(dir.path());
    let t = ThreadId::new("thr_desk_revoke");
    let run = RunId::new("run_desk_revoke");
    let app = "com.apple.Numbers";
    counting.create(&t, created()).unwrap();
    counting.append(&t, filler(20)).unwrap();
    let ask = request_id(&t, &run, app);
    counting
        .append(
            &t,
            vec![
                opened_app(ask.clone(), Some(run.as_str()), RequestOrigin::Engine, app),
                resolved(ask, RequestOutcome::AcceptForSession),
            ],
        )
        .unwrap();
    assert!(desk.always_allowed(&t, app).await);
    assert_eq!(desk.always_allowed_apps(&t).unwrap(), vec![app.to_owned()]);
    assert_eq!(desk.revoke(&t, app).unwrap(), Vec::<String>::new());
    assert!(!desk.always_allowed(&t, app).await);
    assert_eq!(desk.answer(&t, &run, app).await, None);

    let later = RunId::new("run_desk_revoke_2");
    assert_eq!(desk.answer(&t, &later, app).await, None);
    let ask = request_id(&t, &later, app);
    counting
        .append(
            &t,
            vec![
                opened_app(
                    ask.clone(),
                    Some(later.as_str()),
                    RequestOrigin::Engine,
                    app,
                ),
                resolved(ask, RequestOutcome::Decline),
            ],
        )
        .unwrap();
    assert_eq!(desk.answer(&t, &later, app).await, Some(AppAnswer::Deny));
}
