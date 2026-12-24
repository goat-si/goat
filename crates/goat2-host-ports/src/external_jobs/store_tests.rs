use std::sync::Arc;

use goat2_contracts::{
    ExternalJobGrouping, ExternalJobId, OriginClient, OriginClientKind, OriginClientTransport,
    ThreadId,
};

use super::*;

const HOUR: i64 = 60 * 60 * 1000;

fn origin(store: &ExternalJobStore, token: &str, label: &str) -> OriginClient {
    OriginClient {
        key: store.origin_key(token),
        label: label.to_owned(),
        kind: OriginClientKind::Other,
        agent_hint: None,
        transport: OriginClientTransport::Mcp,
    }
}

fn place(selector: JobSelector) -> Placement {
    Placement {
        selector,
        job_title: None,
        launch_title: "Fix the login timeout".to_owned(),
        project_id: None,
        repo: Some("acme/app".to_owned()),
        branch: Some("fix/auth-timeout".to_owned()),
    }
}

fn thread(id: &str) -> JobThread {
    JobThread::local(ThreadId::new(id))
}

fn all(_: &JobThread) -> bool {
    true
}

#[test]
fn two_clients_with_the_same_key_get_two_jobs_and_never_see_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalJobStore::open(dir.path()).unwrap();
    let (a, b) = (origin(&store, "tok_a", "A"), origin(&store, "tok_b", "B"));
    assert_ne!(a.key, b.key);
    for selector in [
        JobSelector::Key("release".into()),
        JobSelector::Session("s1".into()),
        JobSelector::Branch,
        JobSelector::Default,
    ] {
        let of = |who: &OriginClient, id: &str| {
            store
                .bind(who, &place(selector.clone()), &thread(id), 1_000, &all)
                .unwrap()
        };
        let first = of(&a, &format!("a-{selector:?}"));
        let second = of(&b, &format!("b-{selector:?}"));
        assert_ne!(first.job_id, second.job_id, "{selector:?}");
        assert_eq!(
            store.job(&first.job_id, Some(&b.key)).unwrap_err(),
            store
                .job(&ExternalJobId::new("job_nothing"), Some(&b.key))
                .unwrap_err(),
            "another client's job and a missing one answer alike"
        );
        let stolen = store.bind(
            &b,
            &place(JobSelector::Id(first.job_id.clone())),
            &thread("b-steals"),
            1_000,
            &all,
        );
        assert_eq!(stolen.unwrap_err().reason, "job_not_found");
    }
    assert!(
        store
            .jobs(Some(&a.key))
            .iter()
            .all(|job| job.origin.key == a.key)
    );
    assert_eq!(store.jobs(Some(&a.key)).len(), 4);
    assert_eq!(store.jobs(None).len(), 8);
}

#[test]
fn an_origin_key_holds_neither_the_token_id_nor_the_same_value_on_another_host() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let first = ExternalJobStore::open(one.path()).unwrap();
    let key = first.origin_key("tok_secret_id");
    assert!(key.starts_with("oc_") && key.len() == 35);
    assert!(!key.contains("tok_secret_id"));
    drop(first);
    assert_eq!(
        ExternalJobStore::open(one.path())
            .unwrap()
            .origin_key("tok_secret_id"),
        key,
        "stable across a restart"
    );
    assert_ne!(
        ExternalJobStore::open(two.path())
            .unwrap()
            .origin_key("tok_secret_id"),
        key
    );
}

#[test]
fn a_branch_job_takes_launches_for_two_hours_after_the_last_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalJobStore::open(dir.path()).unwrap();
    let who = origin(&store, "tok", "Claude Code");
    let at = |id: &str, ms: i64| {
        store
            .bind(&who, &place(JobSelector::Branch), &thread(id), ms, &all)
            .unwrap()
    };
    let first = at("t1", 0);
    assert_eq!(first.title, "fix/auth-timeout");
    assert_eq!(first.grouping, ExternalJobGrouping::Branch);
    assert_eq!(
        at("t2", 2 * HOUR).job_id,
        first.job_id,
        "the edge is inside"
    );
    assert_eq!(at("t3", 4 * HOUR).job_id, first.job_id, "the window slides");
    let later = at("t4", 6 * HOUR + 1);
    assert_ne!(later.job_id, first.job_id);
    let mut other = place(JobSelector::Branch);
    other.branch = Some("main".to_owned());
    let main = store
        .bind(&who, &other, &thread("t5"), 6 * HOUR + 2, &all)
        .unwrap();
    assert_ne!(main.job_id, later.job_id);
}

#[test]
fn an_explicit_key_never_names_an_automatic_job() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalJobStore::open(dir.path()).unwrap();
    let who = origin(&store, "tok", "Cursor");
    let general = store
        .bind(&who, &place(JobSelector::Default), &thread("t1"), 1, &all)
        .unwrap();
    assert_eq!(general.title, "Cursor · General");
    assert_eq!((general.repo, general.branch), (None, None));
    let named = store
        .bind(
            &who,
            &place(JobSelector::Key(general.job_key.clone())),
            &thread("t2"),
            2,
            &all,
        )
        .unwrap();
    assert_ne!(named.job_id, general.job_id);
}

#[test]
fn launches_at_the_same_time_make_one_job() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(ExternalJobStore::open(dir.path()).unwrap());
    let who = origin(&store, "tok", "A");
    let start = Arc::new(std::sync::Barrier::new(8));
    let ids: Vec<ExternalJobId> = (0..8)
        .map(|i| {
            let (store, who, start) = (store.clone(), who.clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                store
                    .bind(
                        &who,
                        &place(JobSelector::Branch),
                        &thread(&format!("t{i}")),
                        5,
                        &all,
                    )
                    .unwrap()
                    .job_id
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect();
    assert!(ids.iter().all(|id| *id == ids[0]));
    assert_eq!(store.threads(&ids[0]).len(), 8);
}

#[test]
fn a_thread_keeps_its_job_and_everything_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let first = {
        let store = ExternalJobStore::open(dir.path()).unwrap();
        let who = origin(&store, "tok", "A");
        let first = store
            .bind(&who, &place(JobSelector::Branch), &thread("t1"), 0, &all)
            .unwrap();
        // A retried launch far outside the window, and with another selector.
        for selector in [JobSelector::Branch, JobSelector::Session("other".into())] {
            let again = store
                .bind(&who, &place(selector), &thread("t1"), 9 * HOUR, &all)
                .unwrap();
            assert_eq!(again.job_id, first.job_id);
        }
        assert_eq!(store.jobs(None).len(), 1);
        first
    };
    let store = ExternalJobStore::open(dir.path()).unwrap();
    assert_eq!(store.job(&first.job_id, None).unwrap(), first);
    assert_eq!(store.binding(&thread("t1")).unwrap().job_id, first.job_id);
}

#[test]
fn a_launch_brings_an_archived_job_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalJobStore::open(dir.path()).unwrap();
    let who = origin(&store, "tok", "A");
    let job = store
        .bind(&who, &place(JobSelector::Default), &thread("t1"), 1, &all)
        .unwrap();
    assert!(store.set_archived(&job.job_id, true, 2).unwrap());
    assert!(!store.set_archived(&job.job_id, true, 3).unwrap());
    let again = store
        .bind(&who, &place(JobSelector::Default), &thread("t2"), 4, &all)
        .unwrap();
    assert_eq!((again.job_id, again.archived_ms), (job.job_id, None));
}

#[test]
fn a_key_with_a_token_or_control_character_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalJobStore::open(dir.path()).unwrap();
    let token = format!("goat_mcp_{}", "a".repeat(43));
    for key in ["", "  ", "a\nb", token.as_str(), &"x".repeat(201)] {
        let refused = store.check("oc_x", &JobSelector::Key(key.to_owned()));
        assert_eq!(refused.unwrap_err().reason, "invalid_params", "{key:?}");
    }
    let who = origin(&store, "tok", "A");
    let mut titled = place(JobSelector::Key("k".into()));
    titled.job_title = Some(format!("deploy {token}"));
    let job = store.bind(&who, &titled, &thread("t"), 1, &all).unwrap();
    assert!(!job.title.contains("goat_mcp_"));
}

#[test]
fn at_the_limit_only_jobs_without_threads_go() {
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalJobStore::open(dir.path()).unwrap();
    let who = origin(&store, "tok", "A");
    let new = |key: String| NewJob {
        job_key: Some(key),
        title: "t".to_owned(),
        project_id: None,
        repo: None,
        branch: None,
    };
    let kept = store
        .bind(
            &who,
            &place(JobSelector::Key("kept".into())),
            &thread("alive"),
            1,
            &all,
        )
        .unwrap();
    for i in 1..JOBS_PER_ORIGIN_MAX {
        store
            .bind(
                &who,
                &place(JobSelector::Key(format!("k{i}"))),
                &thread(&format!("t{i}")),
                1,
                &all,
            )
            .unwrap();
    }
    let full = store.create(&who, new("one more".into()), 2, &all);
    assert_eq!(full.unwrap_err().reason, "limit_reached");
    let general = store
        .bind(&who, &place(JobSelector::Branch), &thread("auto"), 2, &all)
        .unwrap();
    assert_eq!(general.grouping, ExternalJobGrouping::Default);
    // A launch with a new key is refused before its thread is made, one with a known key is not. A thread that is made
    // already still gets a job.
    let key = |key: &str| JobSelector::Key(key.to_owned());
    let refused = store.check_launch(&who.key, &key("one more"), &all);
    assert_eq!(refused.unwrap_err().reason, "limit_reached");
    assert!(store.check_launch(&who.key, &key(" k1 "), &all).is_ok());
    let late = store
        .bind(&who, &place(key("one more")), &thread("late"), 2, &all)
        .unwrap();
    assert_eq!(late.job_id, general.job_id);
    // Another client is not affected.
    let other = origin(&store, "tok_b", "B");
    assert!(store.create(&other, new("mine".into()), 2, &all).is_ok());
    let alive = |t: &JobThread| t.thread_id.as_str() == "alive";
    assert!(
        store
            .create(&who, new("one more".into()), 3, &alive)
            .is_ok()
    );
    assert!(store.job(&kept.job_id, None).is_ok());
    assert_eq!(store.jobs(Some(&who.key)).len(), 2);
}

#[cfg(unix)]
#[test]
fn the_file_is_private_and_a_symlink_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let store = ExternalJobStore::open(dir.path()).unwrap();
    let file = dir.path().join("external_jobs.sqlite");
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(store);
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&file, other.path().join("external_jobs.sqlite")).unwrap();
    let refused = ExternalJobStore::open(other.path()).err().unwrap();
    assert_eq!(refused.reason, "not_available");
}
