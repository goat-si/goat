use std::sync::Mutex;

use super::*;
use goat2_contracts::{OpenCodexSyncDeferral, OpenCodexSyncUnknownCause};

fn target(host: &str, aliases: &[&str]) -> FleetTarget {
    FleetTarget {
        id: format!("dev-{host}"),
        host: host.to_owned(),
        machine_label: host.to_owned(),
        is_local: false,
        platform: "unknown".to_owned(),
        aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
    }
}

const LINK_A: &str = "lnk_00112233445566aa";
const LINK_B: &str = "lnk_00112233445566bb";

fn links() -> Result<String, String> {
    Ok(serde_json::json!({"links": [
        {"id": LINK_A, "alias": "pen-child-a", "direction": "hub-initiated", "state": "connected"},
        {"id": LINK_B, "alias": "box-b", "routes": ["box-b", "box-b.tail"], "direction": "hub-initiated", "state": "connected"},
        {"id": "lnk_00112233445566cc", "alias": "twin", "direction": "hub-initiated", "state": "connected"},
        {"id": "lnk_00112233445566dd", "alias": "twin", "direction": "hub-initiated", "state": "connected"},
    ]})
    .to_string())
}

#[test]
fn link_ids_and_the_expect_link_floor() {
    assert!(valid_link_id(LINK_A));
    for bad in [
        "lnk_00112233445566AA",
        "lnk_0011",
        "x",
        "lnk_00112233445566aa ",
        "lnk_0011223344556 6a",
    ] {
        assert!(!valid_link_id(bad), "{bad}");
    }
    for ok in ["2.93.0", "ocx 2.93.0", "v2.100.14", "2.94.1-beta.2", "3.0"] {
        assert!(supports_expect_link(ok), "{ok}");
    }
    // An older or unreadable version never runs an unbound sync.
    for old in [
        "2.92.0",
        "2.9.99",
        "",
        "unknown",
        "ocx",
        "2.x.0",
        "2.93.0-beta.1",
        "v2.93.0-rc.2+build",
    ] {
        assert!(!supports_expect_link(old), "{old}");
    }
}

#[test]
fn a_refused_expect_link_keeps_its_typed_reason() {
    let stderr = "Sync refused (child_link_mismatch: other_link); nothing was changed and local providers were not synced.\n{\"phase\":\"child_link_mismatch\",\"reason\":\"other_link\"}\n";
    assert_eq!(
        mismatch_reason(stderr)
            .map(|r| r.as_str().to_owned())
            .as_deref(),
        Some("other_link")
    );
    // A reason a newer OpenCodex adds is "other"; OpenCodex's own words never travel.
    let newer = "{\"phase\":\"child_link_mismatch\",\"reason\":\"brand new; rm -rf\"}";
    assert_eq!(
        mismatch_reason(newer)
            .map(|r| r.as_str().to_owned())
            .as_deref(),
        Some("other")
    );
    assert_eq!(
        mismatch_reason("{\"phase\":\"hub_client_mismatch\",\"reason\":\"other_key\"}"),
        None
    );
    assert_eq!(mismatch_reason("plain text"), None);

    let refused = classify(Some(5), "", stderr, || "exited with code 5".into());
    assert!(
        matches!(refused, OpenCodexChildSyncOutcome::LinkMismatch { ref reason } if reason.as_str() == "other_link"),
        "{refused:?}"
    );
    // Exit 5 without the line is a plain failure.
    assert!(matches!(
        classify(Some(5), "", "boom", || "exited with code 5: boom".into()),
        OpenCodexChildSyncOutcome::Failed { .. }
    ));
    assert_eq!(
        classify(Some(0), "{\"models\":[1,2,3]}", "", String::new),
        OpenCodexChildSyncOutcome::Synced {
            models_loaded: parse_count("{\"models\":[1,2,3]}")
        }
    );
}

fn parse_count(raw: &str) -> u32 {
    super::super::fleet_updater::parse_opencodex_sync_models_count(raw)
}

#[test]
fn values_from_a_peer_are_bounded() {
    let wild: OpenCodexLinkMismatchReason =
        serde_json::from_value(serde_json::json!("x".repeat(500))).unwrap();
    assert_eq!(
        bounded(OpenCodexChildSyncOutcome::LinkMismatch { reason: wild }),
        OpenCodexChildSyncOutcome::LinkMismatch {
            reason: OpenCodexLinkMismatchReasonKnown::Other.into()
        }
    );
    let newer: OpenCodexLinkMismatchReason =
        serde_json::from_value(serde_json::json!("new_reason")).unwrap();
    assert_eq!(
        bounded(OpenCodexChildSyncOutcome::LinkMismatch {
            reason: newer.clone()
        }),
        OpenCodexChildSyncOutcome::LinkMismatch { reason: newer }
    );
    let deferral: OpenCodexSyncDeferral =
        serde_json::from_value(serde_json::json!("Not A Token")).unwrap();
    assert!(matches!(
        bounded(OpenCodexChildSyncOutcome::Deferred { reason: deferral, busy_threads: None }),
        OpenCodexChildSyncOutcome::Deferred { ref reason, .. } if reason.as_str() == "activity_unknown"
    ));
    let cause: OpenCodexSyncUnknownCause =
        serde_json::from_value(serde_json::json!("UPPER")).unwrap();
    assert!(matches!(
        bounded(OpenCodexChildSyncOutcome::Unknown { cause }),
        OpenCodexChildSyncOutcome::Unknown { ref cause } if cause.as_str() == "stream_lost"
    ));
    let OpenCodexChildSyncOutcome::Failed { error } = bounded(OpenCodexChildSyncOutcome::Failed {
        error: format!("line\n{}", "y".repeat(5000)),
    }) else {
        panic!()
    };
    assert!(
        !error.contains('\n') && error.chars().count() <= MAX_ERROR_CHARS + 1,
        "{}",
        error.len()
    );
}

#[test]
fn a_child_is_bound_to_the_one_home_link_that_names_it() {
    let status = links().unwrap();
    assert_eq!(
        link_for(&status, &target("pen-child-a", &[]))
            .unwrap()
            .as_deref(),
        Some(LINK_A)
    );
    // By an alias of the target, case-insensitively, or by one of the link's routes.
    assert_eq!(
        link_for(&status, &target("goat2-child-a", &["PEN-child-a"]))
            .unwrap()
            .as_deref(),
        Some(LINK_A)
    );
    assert_eq!(
        link_for(&status, &target("box-b.tail", &[]))
            .unwrap()
            .as_deref(),
        Some(LINK_B)
    );
    // No link, or two links naming it: no binding.
    assert_eq!(link_for(&status, &target("elsewhere", &[])).unwrap(), None);
    assert_eq!(link_for(&status, &target("twin", &[])).unwrap(), None);
    assert!(link_for("not json", &target("x", &[])).is_err());
}

struct FakeSyncer {
    answer: ChildSyncAnswer,
    asked: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl ChildSyncer for FakeSyncer {
    async fn child_sync(
        &self,
        child: &FleetTarget,
        link_id: &str,
        deadline: Duration,
    ) -> ChildSyncAnswer {
        assert_eq!(deadline, CHILD_SYNC_DEADLINE);
        self.asked
            .lock()
            .unwrap()
            .push((child.host.clone(), link_id.to_owned()));
        self.answer.clone()
    }
}

fn syncer(answer: ChildSyncAnswer) -> FakeSyncer {
    FakeSyncer {
        answer,
        asked: Mutex::new(Vec::new()),
    }
}

#[tokio::test]
async fn each_answer_lands_in_its_own_list() {
    let child = target("pen-child-a", &[]);
    let links = links();
    // No way to reach Children over Pen: never synced, deferred as not fenced.
    assert!(matches!(
        sync_child(&child, &links, None).await,
        ChildResult::Deferred(ref d) if d.reason.as_str() == "not_fenced"
    ));
    // No link to it: deferred, and the Child is never asked.
    let fake = syncer(ChildSyncAnswer::TooOld);
    assert!(matches!(
        sync_child(&target("elsewhere", &[]), &links, Some(&fake)).await,
        ChildResult::Deferred(ref d) if d.reason.as_str() == "no_link"
    ));
    assert!(fake.asked.lock().unwrap().is_empty());
    // The Home's links could not be read: failed, the Child is never asked.
    let fake = syncer(ChildSyncAnswer::TooOld);
    assert!(matches!(
        sync_child(&child, &Err("ocx missing".into()), Some(&fake)).await,
        ChildResult::Failed(ref f) if f.error.contains("ocx missing")
    ));
    assert!(fake.asked.lock().unwrap().is_empty());

    type Expect = fn(&ChildResult) -> bool;
    let cases: Vec<(ChildSyncAnswer, Expect)> = vec![
        (
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Synced { models_loaded: 7 }),
            |r| {
                matches!(
                    r,
                    ChildResult::Synced {
                        models_loaded: 7,
                        ..
                    }
                )
            },
        ),
        (
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Deferred {
                reason: OpenCodexSyncDeferralKnown::Busy.into(),
                busy_threads: Some(2),
            }),
            |r| matches!(r, ChildResult::Deferred(d) if d.reason.as_str() == "busy" && d.busy_threads == Some(2)),
        ),
        (
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::LinkMismatch {
                reason: OpenCodexLinkMismatchReasonKnown::OtherLink.into(),
            }),
            |r| matches!(r, ChildResult::Failed(f) if f.link_mismatch.as_ref().is_some_and(|m| m.as_str() == "other_link")),
        ),
        (
            ChildSyncAnswer::Answered(OpenCodexChildSyncOutcome::Unknown {
                cause: OpenCodexSyncUnknownCauseKnown::TimedOut.into(),
            }),
            |r| matches!(r, ChildResult::Unknown(u) if u.cause.as_str() == "timed_out"),
        ),
        (
            ChildSyncAnswer::Lost(OpenCodexSyncUnknownCauseKnown::StreamLost.into()),
            |r| matches!(r, ChildResult::Unknown(u) if u.cause.as_str() == "stream_lost"),
        ),
        (
            ChildSyncAnswer::NotMember,
            |r| matches!(r, ChildResult::Deferred(d) if d.reason.as_str() == "not_fenced"),
        ),
        (
            ChildSyncAnswer::TooOld,
            |r| matches!(r, ChildResult::Deferred(d) if d.reason.as_str() == "child_too_old"),
        ),
        (
            ChildSyncAnswer::Unreachable("pen down".into()),
            |r| matches!(r, ChildResult::Failed(f) if f.error.contains("pen down") && f.link_mismatch.is_none()),
        ),
    ];
    for (answer, expect) in cases {
        let fake = syncer(answer.clone());
        let result = sync_child(&child, &links, Some(&fake)).await;
        assert!(expect(&result), "{answer:?} -> {result:?}");
        // The Child is asked for exactly this Home's link to it.
        assert_eq!(
            *fake.asked.lock().unwrap(),
            vec![("pen-child-a".to_owned(), LINK_A.to_owned())]
        );
    }
}

/// Review r1 P1: an OpenCodex Home's own sync also syncs every connected Child over SSH (its fan-out), unfenced. A Home
/// that fans out syncs itself alone and never falls back to a plain sync.
#[test]
fn a_home_that_fans_out_syncs_itself_alone() {
    let fanout = r#"{"contracts":["update.orchestrated/1","sync.home-fanout/1"]}"#;
    let script = home_sync_script("PATH=x; export PATH\n", "'/bin/ocx'", Some(0), fanout).unwrap();
    assert_eq!(
        script,
        "PATH=x; export PATH\nexec '/bin/ocx' sync --local-only --json </dev/null\n"
    );
    assert!(
        !script.contains("||"),
        "no fallback to a sync that fans out"
    );
    // Any ocx that answers contracts knows --local-only: used even when the contract has another name.
    let renamed = home_sync_script(
        "",
        "ocx",
        Some(0),
        r#"{"contracts":["sync.home-fanout/2"]}"#,
    )
    .unwrap();
    assert_eq!(renamed, "exec ocx sync --local-only --json </dev/null\n");
    // An OpenCodex older than contracts (exit 64) has no fan-out: the old sync.
    let old = home_sync_script("", "ocx", Some(UNKNOWN_COMMAND_EXIT), "").unwrap();
    assert!(
        old.starts_with("ocx sync --json") && !old.contains("--local-only"),
        "{old}"
    );
    // Anything else: nothing is synced.
    for (code, out) in [
        (Some(1), ""),
        (None, ""),
        (Some(0), "not json"),
        (Some(0), "{}"),
    ] {
        assert!(
            home_sync_script("", "ocx", code, out).is_err(),
            "{code:?} {out}"
        );
    }
}
