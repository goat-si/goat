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
    fn recorded_links(&self) -> Result<Vec<IssuedHomeLink>, LedgerError> {
        self.log("ledger".into());
        self.ledger
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(Ok(Vec::new()))
    }
    fn forget_recorded(&self, link_id: &str) {
        self.log(format!("forget {link_id}"));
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
        self.revoke_ok
    }
}

async fn run_with(fake: &Fake, previous: Option<Frozen>) -> Cleanup {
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
    let out = run_with(&fake, None).await;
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
        let out = run_with(&fake, None).await;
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
    let out = run_with(&fake, None).await;
    assert_eq!(out.child.outcome, "timed_out");
    assert_eq!(out.home.revoked, [LINK]);
    assert_eq!(started.elapsed(), CHILD_BUDGET);
    // The Child answered nothing: its link is fixed by a later answer.
    assert!(!out.frozen.unwrap().child_answered);
}

#[tokio::test(start_paused = true)]
async fn a_hanging_home_times_out_and_changes_nothing() {
    let fake = Fake {
        home_hangs: true,
        ..Fake::new()
    };
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 1)]));
    let started = Instant::now();
    let out = run_with(&fake, None).await;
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
    let out = run_with(&fake, None).await;
    assert_eq!(fake.calls(), ["status", "ledger", "freeze"]);
    assert_eq!(out.child.outcome, "not_attached");
    assert_eq!(out.home.outcome, "none");
    // An unreadable ledger is its own outcome and revokes nothing.
    let fake = Fake::new();
    *fake.ledger.lock().unwrap() = Some(Err(LedgerError::Unreadable));
    let out = run_with(&fake, None).await;
    assert_eq!(out.home.outcome, "ledger_unreadable");
    assert!(!fake.calls().contains(&"home status".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn another_homes_link_is_left_alone() {
    let fake = Fake::new();
    let mut s = OpenCodexChildLinkStatus::detached();
    s.state = OpenCodexChildLinkState::Attached;
    *fake.status.lock().unwrap() = Some(ChildLinkAnswer::Status(s));
    let out = run_with(&fake, None).await;
    assert_eq!(out.child.outcome, "not_owner");
    assert!(!fake.calls().iter().any(|c| c.starts_with("detach")));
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
    let out = run_with(&fake, None).await;
    assert_eq!(out.home.conflict, [LINK]);
    assert_eq!(out.home.gone, [OTHER]);
    assert_eq!(out.home.outcome, "incomplete");
    assert!(!fake.calls().iter().any(|c| c.starts_with("revoke")));
    // A row that is no longer a lease is not revoked either (a plain revoke of an SSH link may reach it over SSH).
    let fake = Fake::new();
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 2)]));
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[(LINK, None)])));
    assert_eq!(run_with(&fake, None).await.home.conflict, [LINK]);
}

#[tokio::test(start_paused = true)]
async fn a_retry_acts_only_on_its_frozen_targets() {
    // The first attempt saw no attached link and no recorded Home link; meanwhile a new link was issued and attached.
    let previous = Frozen {
        child_answered: true,
        ..Frozen::default()
    };
    let fake = Fake::new();
    *fake.status.lock().unwrap() = Some(owned(OTHER, OpenCodexChildLinkState::Attached));
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(OTHER, 1)]));
    *fake.home.lock().unwrap() = Some(HomeLinksRead::Links(lease_status(&[(
        OTHER,
        Some(("vm-1", 1)),
    )])));
    let out = run_with(&fake, Some(previous.clone())).await;
    assert_eq!(out.child.outcome, "replaced");
    assert_eq!(out.home.outcome, "none");
    assert_eq!(fake.calls(), ["status", "freeze"]);
    assert_eq!(out.frozen, Some(previous));
}

#[tokio::test(start_paused = true)]
async fn nothing_changes_when_the_targets_cannot_be_kept() {
    let fake = Fake {
        freeze_ok: false,
        ..Fake::new()
    };
    *fake.status.lock().unwrap() = Some(owned(LINK, OpenCodexChildLinkState::Attached));
    *fake.ledger.lock().unwrap() = Some(Ok(vec![issued(LINK, 1)]));
    let out = run_with(&fake, None).await;
    assert_eq!(fake.calls(), ["status", "ledger", "freeze"]);
    assert_eq!(
        (out.child.outcome, out.home.outcome),
        ("not_run", "not_run")
    );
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
        child_answered: true,
        child_link_id: Some(LINK.to_owned()),
        ..Frozen::default()
    };
    let data = with_summary(
        Some(json!({"wiped": []})),
        json!({"frozen": serde_json::to_value(&frozen).unwrap()}),
    );
    assert_eq!(data["wiped"], json!([]));
    assert_eq!(Frozen::from_stage_data(Some(&data)), Some(frozen));
    let bad = json!({"opencodex": {"frozen": {"homeLinks": [{"linkId": KEY, "instanceId": "vm-1", "generation": 1}]}}});
    assert_eq!(Frozen::from_stage_data(Some(&bad)), None);
    assert_eq!(Frozen::from_stage_data(None), None);
}
