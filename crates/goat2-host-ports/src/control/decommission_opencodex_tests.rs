use std::sync::Mutex;

use super::*;
use goat2_contracts::opencodex_child_link::OpenCodexChildLinkStatus;

const LINK: &str = "lnk_00000000000000aa";
const OTHER: &str = "lnk_00000000000000bb";
const KEY: &str = "ocx_data_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn owned(link: &str, state: OpenCodexChildLinkState) -> ChildLinkAnswer {
    let mut s = OpenCodexChildLinkStatus::detached();
    s.state = state;
    s.owned_by_caller = true;
    s.link_id = Some(link.to_owned());
    s.last_error = Some(format!("forward said {KEY}"));
    ChildLinkAnswer::Status(s)
}

fn issued(link: &str, generation: u64) -> IssuedHomeLink {
    IssuedHomeLink {
        device_id: "vm-1".to_owned(),
        pen_node_id: "node-a".to_owned(),
        link_id: link.to_owned(),
        instance_id: "vm-1".to_owned(),
        generation,
        issued_at_ms: 1,
    }
}

fn lease_status(rows: &[(&str, Option<(&str, u64)>)]) -> String {
    let links: Vec<Value> = rows
        .iter()
        .map(|(id, lease)| match lease {
            Some((instance, generation)) => json!({"id": id, "alias": instance, "lease": {"instanceId": instance, "generation": generation, "expiresAt": "2030-01-01T00:00:00Z"}}),
            None => json!({"id": id, "alias": "vm-1"}),
        })
        .collect();
    json!({"links": links}).to_string()
}

#[derive(Default)]
struct Fake {
    status: Mutex<Option<ChildLinkAnswer>>,
    detach: Mutex<Option<ChildLinkAnswer>>,
    /// The Child never answers.
    child_hangs: bool,
    ledger: Mutex<Option<Result<Vec<IssuedHomeLink>, LedgerError>>>,
    home: Mutex<Option<HomeLinksRead>>,
    home_hangs: bool,
    revoke_ok: bool,
    /// How long each revoke takes.
    revoke_takes: Duration,
    freeze_ok: bool,
    frozen: Mutex<Vec<Frozen>>,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn new() -> Self {
        Self {
            revoke_ok: true,
            freeze_ok: true,
            ..Self::default()
        }
    }
    fn log(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl CleanupEffects for Fake {
    async fn child(&self, request: OpenCodexChildLinkRequest) -> ChildLinkAnswer {
        let answer = match &request {
            OpenCodexChildLinkRequest::Status {} => {
                self.log("status".into());
                self.status.lock().unwrap().clone()
            }
            OpenCodexChildLinkRequest::Detach { link_id } => {
                self.log(format!("detach {link_id}"));
                self.detach.lock().unwrap().clone()
            }
            OpenCodexChildLinkRequest::Attach { .. } => panic!("the cleanup never attaches"),
        };
        if self.child_hangs {
            std::future::pending::<()>().await;
        }
        answer.unwrap_or(ChildLinkAnswer::Unreachable)
    }
    async fn recorded_links(&self) -> Result<Vec<IssuedHomeLink>, LedgerError> {
        self.log("ledger".into());
        self.ledger
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(Ok(Vec::new()))
    }
    async fn forget_recorded(&self, link_ids: &[String]) {
        self.log(format!("forget {}", link_ids.join(",")));
    }
    fn freeze(&self, frozen: &Frozen) -> bool {
        self.log("freeze".into());
        self.frozen.lock().unwrap().push(frozen.clone());
        self.freeze_ok
    }
    async fn home_links(&self) -> HomeLinksRead {
        self.log("home status".into());
        if self.home_hangs {
            std::future::pending::<()>().await;
        }
        self.home
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(HomeLinksRead::Unreadable)
    }
    async fn home_revoke(&self, link_id: &str) -> bool {
        self.log(format!("revoke {link_id}"));
        tokio::time::sleep(self.revoke_takes).await;
        self.revoke_ok
    }
}

async fn run_with(fake: &Fake, previous: Previous) -> Cleanup {
    run(fake, previous, CHILD_BUDGET, HOME_BUDGET).await
}

#[tokio::test(start_paused = true)]
async fn an_owned_link_is_detached_then_the_recorded_lease_revoked() {
    let fake = Fake::new();
    *fake.status.lock().unwrap() = Some(owned(LINK, OpenCodexChildLinkState::Attached));
    *fake.detach.lock().unwrap() =
        Some(ChildLinkAnswer::Status(OpenCodexChildLinkStatus::detached()));
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 2)]));
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[(
        LINK,
        Some(("vm-1", 2)),
    )])));
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(
        fake.calls(),
        [
            "status",
            "ledger",
            "freeze",
            &format!("detach {LINK}"),
            "home status",
            &format!("revoke {LINK}"),
            &format!("forget {LINK}")
        ]
    );
    assert_eq!(out.child.outcome, "detached");
    assert_eq!(out.child.link_id.as_deref(), Some(LINK));
    assert_eq!(out.home.outcome, "done");
    assert_eq!(out.home.revoked, [LINK]);
    assert_eq!(
        fake.frozen.lock().unwrap().len(),
        1,
        "the targets are written once"
    );
    let value = out.to_value();
    assert_eq!(value["frozen"]["childLinkId"], LINK);
    assert!(!value.to_string().contains(KEY), "{value}");
}

#[tokio::test(start_paused = true)]
async fn failed_and_uncertain_owned_links_are_detached_and_only_detached_counts() {
    for state in [
        OpenCodexChildLinkState::Failed,
        OpenCodexChildLinkState::Uncertain,
    ] {
        let fake = Fake::new();
        *fake.status.lock().unwrap() = Some(owned(LINK, state));
        *fake.detach.lock().unwrap() = Some(owned(LINK, OpenCodexChildLinkState::Uncertain));
        let out = run_with(&fake, Previous::None).await;
        assert!(fake.calls().contains(&format!("detach {LINK}")));
        assert_eq!(
            (out.child.outcome, out.child.reason),
            ("failed", Some("not_detached"))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_hanging_child_times_out_and_the_home_keeps_its_own_budget() {
    let fake = Fake {
        child_hangs: true,
        ..Fake::new()
    };
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 1)]));
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[(
        LINK,
        Some(("vm-1", 1)),
    )])));
    let started = Instant::now();
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(out.child.outcome, "timed_out");
    assert_eq!(out.home.revoked, [LINK]);
    assert_eq!(started.elapsed(), CHILD_BUDGET);
    // The Child answered nothing: no link of it is ever detached by this decommission.
    assert!(out.frozen.unwrap().get("childLinkId").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_hanging_home_times_out_and_changes_nothing() {
    let fake = Fake {
        home_hangs: true,
        ..Fake::new()
    };
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 1)]));
    let started = Instant::now();
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(out.child.outcome, "unreachable");
    assert_eq!(out.home.outcome, "timed_out");
    assert_eq!(started.elapsed(), HOME_BUDGET);
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| c.starts_with("revoke") || c.starts_with("forget"))
    );
}

#[tokio::test(start_paused = true)]
async fn no_recorded_link_asks_nothing_of_the_home() {
    let fake = Fake::new();
    *fake.status.lock().unwrap() =
        Some(ChildLinkAnswer::Status(OpenCodexChildLinkStatus::detached()));
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(fake.calls(), ["status", "ledger", "freeze"]);
    assert_eq!(out.child.outcome, "not_attached");
    assert_eq!(out.home.outcome, "none");
    // An unreadable ledger is its own outcome and revokes nothing.
    let fake = Fake::new();
    *fake.ledger.lock().unwrap() = Some(Err(LedgerError::Unreadable));
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(out.home.outcome, "ledger_unreadable");
    assert!(!fake.calls().contains(&"home status".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn another_homes_link_and_another_pen_node_are_left_alone() {
    let fake = Fake::new();
    let mut s = OpenCodexChildLinkStatus::detached();
    s.state = OpenCodexChildLinkState::Attached;
    *fake.status.lock().unwrap() = Some(ChildLinkAnswer::Status(s));
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(out.child.outcome, "not_owner");
    assert!(!fake.calls().iter().any(|c| c.starts_with("detach")));
    let fake = Fake::new();
    *fake.status.lock().unwrap() = Some(ChildLinkAnswer::IdentityChanged);
    assert_eq!(
        run_with(&fake, Previous::None).await.child.outcome,
        "identity_changed"
    );
}

#[tokio::test(start_paused = true)]
async fn only_the_frozen_lease_of_the_same_generation_is_revoked() {
    let fake = Fake::new();
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 2), issued(OTHER, 1)]));
    // LINK was replaced by a newer generation; OTHER is gone from the Home.
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[(
        LINK,
        Some(("vm-1", 3)),
    )])));
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(out.home.conflict, [LINK]);
    assert_eq!(out.home.gone, [OTHER]);
    assert_eq!(out.home.outcome, "incomplete");
    assert!(!fake.calls().iter().any(|c| c.starts_with("revoke")));
    assert!(fake.calls().contains(&format!("forget {OTHER}")));
    // A row that is no longer a lease is not revoked either (a plain revoke of an SSH link may reach it over SSH).
    let fake = Fake::new();
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 2)]));
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[(LINK, None)])));
    assert_eq!(run_with(&fake, Previous::None).await.home.conflict, [LINK]);
}

#[tokio::test(start_paused = true)]
async fn a_retry_acts_only_on_its_frozen_targets() {
    // The first attempt got no answer from the Child and found no recorded Home link.
    let first = Fake::new();
    let out = run_with(&first, Previous::None).await;
    assert_eq!(out.child.outcome, "unreachable");
    let frozen = first.frozen.lock().unwrap()[0].clone();
    assert_eq!(frozen, Frozen::default());
    // Meanwhile a new link was issued and attached: the retry neither detaches nor revokes it, nor rewrites its targets.
    let fake = Fake::new();
    *fake.status.lock().unwrap() = Some(owned(OTHER, OpenCodexChildLinkState::Attached));
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(OTHER, 1)]));
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[(
        OTHER,
        Some(("vm-1", 1)),
    )])));
    let out = run_with(&fake, Previous::Frozen(frozen.clone())).await;
    assert_eq!(out.child.outcome, "replaced");
    assert_eq!(out.home.outcome, "none");
    assert_eq!(fake.calls(), ["status"]);
    assert_eq!(out.frozen, Some(serde_json::to_value(&frozen).unwrap()));
}

#[tokio::test(start_paused = true)]
async fn nothing_changes_when_the_targets_cannot_be_kept_and_no_retry_acts_either() {
    let fake = Fake {
        freeze_ok: false,
        ..Fake::new()
    };
    *fake.status.lock().unwrap() = Some(owned(LINK, OpenCodexChildLinkState::Attached));
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 1)]));
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(fake.calls(), ["status", "ledger", "freeze"]);
    assert_eq!(
        (out.child.outcome, out.home.outcome),
        ("not_run", "not_run")
    );
    // The stage then fails and keeps this summary; a resumed decommission finds a replacement link attached and
    // recorded, and still asks and changes nothing.
    let kept = with_summary(Some(json!({"phase": "failed"})), out.to_value());
    assert_eq!(Previous::from_stage_data(Some(&kept)), Previous::Unreadable);
    let retry = Fake::new();
    *retry.status.lock().unwrap() = Some(owned(OTHER, OpenCodexChildLinkState::Attached));
    *retry.ledger.lock().unwrap() = Some(Ok(vec![issued(OTHER, 2)]));
    let out = run_with(&retry, Previous::from_stage_data(Some(&kept))).await;
    assert!(retry.calls().is_empty(), "{:?}", retry.calls());
    assert_eq!(
        (out.child.outcome, out.child.reason),
        ("not_run", Some("frozen_unreadable"))
    );
}

#[tokio::test(start_paused = true)]
async fn unreadable_earlier_targets_change_nothing_and_are_never_echoed() {
    let fake = Fake::new();
    *fake.status.lock().unwrap() = Some(owned(LINK, OpenCodexChildLinkState::Attached));
    let out = run_with(&fake, Previous::Unreadable).await;
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    assert_eq!(
        (out.child.outcome, out.child.reason),
        ("not_run", Some("frozen_unreadable"))
    );
    assert_eq!(out.to_value()["frozen"], "unreadable");
}

#[tokio::test(start_paused = true)]
async fn past_the_home_budget_no_revoke_starts() {
    let fake = Fake {
        revoke_takes: HOME_BUDGET + Duration::from_secs(10),
        ..Fake::new()
    };
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 1), issued(OTHER, 1)]));
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[
        (LINK, Some(("vm-1", 1))),
        (OTHER, Some(("vm-1", 1))),
    ])));
    let out = run_with(&fake, Previous::None).await;
    assert_eq!(out.home.failed, [LINK, OTHER]);
    let calls = fake.calls();
    assert_eq!(
        calls.iter().filter(|c| c.starts_with("revoke")).count(),
        1,
        "{calls:?}"
    );
    assert!(!calls.iter().any(|c| c.starts_with("forget")), "{calls:?}");
}

#[tokio::test(start_paused = true)]
async fn a_home_row_without_a_valid_id_is_never_read_as_gone() {
    for rows in [
        json!([{"alias": "vm-1"}]),
        json!([{"id": "not-a-link", "alias": "vm-1"}]),
    ] {
        let fake = Fake::new();
        *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 1)]));
        *fake.home.lock().unwrap() =
            Some(HomeLinksRead::Links(json!({ "links": rows }).to_string()));
        let out = run_with(&fake, Previous::None).await;
        assert_eq!(out.home.outcome, "unreadable");
        assert!(!fake.calls().iter().any(|c| c.starts_with("forget")));
    }
}

#[test]
fn only_known_refusals_are_kept() {
    assert_eq!(refusal_token("busy"), "busy");
    assert_eq!(refusal_token("not_pen_member"), "not_pen_member");
    assert_eq!(refusal_token(KEY), "other");
    assert_eq!(refusal_token("Bearer abc"), "other");
}

#[test]
fn frozen_targets_are_read_back_only_when_well_formed() {
    let frozen = Frozen {
        home_links: vec![FrozenHomeLink {
            link_id: LINK.to_owned(),
            instance_id: "vm-1".to_owned(),
            generation: 2,
        }],
        child_link_id: Some(LINK.to_owned()),
        ..Frozen::default()
    };
    let data = with_summary(
        Some(json!({"wiped": []})),
        json!({"frozen": serde_json::to_value(&frozen).unwrap()}),
    );
    assert_eq!(data["wiped"], json!([]));
    assert_eq!(
        Previous::from_stage_data(Some(&data)),
        Previous::Frozen(frozen)
    );
    for bad in [
        json!({"linkId": KEY, "instanceId": "vm-1", "generation": 1}),
        json!({"linkId": LINK, "instanceId": KEY, "generation": 1}),
    ] {
        let data = json!({"opencodex": {"frozen": {"homeLinks": [bad]}}});
        assert!(Previous::from_stage_data(Some(&data)) == Previous::Unreadable);
    }
    assert_eq!(Previous::from_stage_data(None), Previous::None);
    // A summary of an earlier attempt without targets is never read as a first attempt.
    assert_eq!(
        Previous::from_stage_data(Some(
            &json!({"opencodex": {"child": {"outcome": "not_run"}}})
        )),
        Previous::Unreadable
    );
    assert_eq!(
        Previous::from_stage_data(Some(&json!({"wiped": []}))),
        Previous::None
    );
}

#[test]
fn only_the_first_start_of_the_stage_may_fix_targets() {
    let started = with_summary(None, attempt_started());
    // The call that started the stage (and wrote the marker) fixes the targets.
    assert_eq!(Previous::for_attempt(true, Some(&started)), Previous::None);
    // After a restart or a lost save: the marker, or no summary at all, lets nothing act.
    assert_eq!(
        Previous::for_attempt(false, Some(&started)),
        Previous::Unreadable
    );
    assert_eq!(Previous::for_attempt(false, None), Previous::Unreadable);
    assert_eq!(
        Previous::for_attempt(false, Some(&json!({"phase": "failed"}))),
        Previous::Unreadable
    );
    // Kept targets are acted on by every later call.
    let frozen = Frozen::default();
    let kept = with_summary(
        None,
        json!({"frozen": serde_json::to_value(&frozen).unwrap()}),
    );
    assert_eq!(
        Previous::for_attempt(false, Some(&kept)),
        Previous::Frozen(frozen)
    );
}
