use super::*;
use crate::{
    AuthenticatedPrincipal,
    broadcast::BroadcastGuard,
    deadlock::WaitGraph,
    delivery::{DeliveryStep, ackable, advance},
    loop_guard::{HopCheck, LoopGuard, ReplyParent},
    plan::{apply_update, empty_plan},
    trust::{authority_of, check_join_partition, provenance_for},
    wake::BoardEffectiveWakePolicy,
};
use goat2_contracts::*;

fn post() -> BoardPostInput {
    BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: BoardId::new("brd_1"),
        kind: BoardEventKind::Ask,
        text: "text".into(),
        to: vec![],
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: vec![],
        client_request_id: "id".into(),
    }
}
fn event() -> BoardEvent {
    BoardEvent {
        channel: None,
        outcome_id: None,
        board_id: BoardId::new("brd_1"),
        epoch: BoardEpoch::new("epoch"),
        seq: 1,
        event_id: BoardEventId::new("event"),
        author: BoardPrincipal::Person,
        kind: BoardEventKind::Ask,
        text: "x".into(),
        to: vec![],
        broadcast: false,
        reply_to: None,
        root_event_id: BoardEventId::new("event"),
        hop: 0,
        membership_generation: 1,
        urgent: false,
        attachment_ids: vec![],
        provenance: BoardProvenance::Trusted,
        created_at: "time".into(),
        client_request_id: None,
        system: None,
    }
}
struct Admission;
impl AttachmentAdmission for Admission {
    fn admitted(&self, id: &BoardAttachmentId) -> Option<AdmittedAttachment> {
        match id.as_str() {
            "att_unknown" => None,
            s => Some(AdmittedAttachment {
                size_bytes: if s == "att_big" {
                    BOARD_ATTACHMENTS_MAX_TOTAL_BYTES + 1
                } else {
                    1
                },
                regular_file: s != "att_link",
                secret_like: s == "att_secret",
            }),
        }
    }
}
#[test]
fn f02_text_boundaries() {
    let mut p = post();
    p.text = "x".repeat(8192);
    assert!(validate_post(&p, &NoAttachments).is_ok());
    p.text.push('x');
    assert!(matches!(
        validate_post(&p, &NoAttachments),
        Err(BoardError::PayloadTooLarge { actual: 8193, .. })
    ));
    p.text = "é".repeat(4097);
    assert!(matches!(
        validate_post(&p, &NoAttachments),
        Err(BoardError::PayloadTooLarge { actual: 8194, .. })
    ));
}
#[test]
fn f03_attachment_admission() {
    let mut p = post();
    for id in [
        "../x",
        "/etc/passwd",
        "C:\\x",
        "att_../x",
        "att_a/b",
        "att_link",
        "att_secret",
        "att_big",
        "att_unknown",
    ] {
        p.attachment_ids = vec![BoardAttachmentId::new(id)];
        assert!(validate_post(&p, &Admission).is_err(), "{id}");
    }
    p.attachment_ids = vec![BoardAttachmentId::new("att_a"); 2];
    assert!(validate_post(&p, &Admission).is_err());
    p.attachment_ids = (0..5)
        .map(|i| BoardAttachmentId::new(format!("att_{i}")))
        .collect();
    assert!(validate_post(&p, &Admission).is_err());
    p.attachment_ids.pop();
    assert!(validate_post(&p, &Admission).is_ok());
}
#[test]
fn f07_hops_rings_cooldown_rate() {
    let mut guard = LoopGuard::default();
    let root = BoardEventId::new("r");
    let a = BoardPrincipal::Member {
        member_id: BoardMemberId::new("a"),
    };
    let b = BoardPrincipal::Member {
        member_id: BoardMemberId::new("b"),
    };
    let c = BoardPrincipal::Member {
        member_id: BoardMemberId::new("c"),
    };
    let person = BoardPrincipal::Person;
    macro_rules! check {
        ($author:expr, $owner:expr, $now:expr, $hop:expr, $kind:expr) => {{
            let hop: Option<u32> = $hop;
            HopCheck {
                author: $author,
                author_is_owner: $owner,
                to: &[],
                root_event_id: &root,
                reply_to: hop.map(|h| ReplyParent {
                    hop: h,
                    kind: $kind,
                    author: &person,
                }),
                now_ms: $now,
            }
        }};
    }
    let kind = BoardEventKind::Ask;
    assert_eq!(guard.check(&check!(&a, false, 0, Some(3), &kind)), Ok(4));
    assert!(matches!(
        guard.check(&check!(&a, false, 0, Some(4), &kind)),
        Err(BoardError::HopLimit { .. })
    ));
    for (i, author) in [&a, &b, &c].iter().enumerate() {
        let x = check!(author, false, i as u64, None, &kind);
        assert!(guard.check(&x).is_ok());
        guard.record(&x, 0);
    }
    assert!(matches!(
        guard.check(&check!(&a, false, 4, None, &kind)),
        Err(BoardError::LoopDetected)
    ));
    let reset = check!(&person, false, 5, Some(9), &kind);
    assert_eq!(guard.check(&reset), Ok(0));
    guard.record(&reset, 0);
    assert!(guard.check(&check!(&a, false, 6, None, &kind)).is_ok());
    assert!(matches!(
        guard.check(&check!(&a, false, 6, Some(0), &BoardEventKind::System)),
        Err(BoardError::Forbidden(_))
    ));
    let recipient = [BoardMemberId::new("to")];
    let pair = |now| HopCheck {
        author: &a,
        author_is_owner: false,
        to: &recipient,
        root_event_id: &root,
        reply_to: None,
        now_ms: now,
    };
    let mut g = LoopGuard::default();
    g.record(&pair(0), 0);
    assert!(matches!(
        g.check(&pair(29_999)),
        Err(BoardError::Cooldown { .. })
    ));
    assert!(g.check(&pair(30_000)).is_ok());
    let mut g = LoopGuard::default();
    for i in 0..20 {
        let x = check!(&a, false, i, None, &kind);
        assert!(g.check(&x).is_ok());
        g.record(&x, 0);
    }
    assert!(matches!(
        g.check(&check!(&a, false, 20, None, &kind)),
        Err(BoardError::RateLimited { .. })
    ));
    g.note_rate_trip(&a, 20);
    assert!(g.check(&check!(&a, false, 599_020, None, &kind)).is_err());
    assert!(g.check(&check!(&a, false, 600_020, None, &kind)).is_ok());
    g.prune(1_200_020);
    assert!(g.check(&check!(&a, false, 1_200_020, None, &kind)).is_ok());
}
#[test]
fn f08_graph_cycles_and_removal() {
    let mut g = WaitGraph::default();
    let a = ThreadId::new("a");
    let b = ThreadId::new("b");
    let c = ThreadId::new("c");
    let r = BoardEventId::new("r");
    let s = BoardEventId::new("s");
    let board = BoardId::new("one");
    let other = BoardId::new("two");
    g.try_add(&a, std::slice::from_ref(&b), &r, &board).unwrap();
    g.try_add(&b, std::slice::from_ref(&c), &s, &other).unwrap();
    assert!(
        matches!(g.try_add(&c, std::slice::from_ref(&a), &s, &board), Err(BoardError::CrossedDeadlock { existing_request_id }) if existing_request_id == r)
    );
    assert_eq!(g.edge_count(), 2);
    assert!(matches!(
        g.try_add(&a, &[c], &s, &other),
        Err(BoardError::NestedWait)
    ));
    assert_eq!(g.remove_request(&r), 1);
    assert_eq!(g.remove_waiter(&b), 1);
    assert_eq!(g.remove_board(&board), 0);
}
#[test]
fn f11_broadcast_limits() {
    let mut g = BroadcastGuard::default();
    let p = BoardPrincipal::Person;
    let m = BoardPrincipal::Member {
        member_id: BoardMemberId::new("m"),
    };
    assert!(g.check(&p, false, 32, 0).is_ok());
    assert!(g.check(&m, true, 32, 0).is_ok());
    assert!(g.check(&m, false, 1, 0).is_err());
    assert!(g.check(&p, false, 33, 0).is_err());
    g.record(0);
    assert!(g.check(&p, false, 1, 59_999).is_err());
    assert!(g.check(&p, false, 1, 60_000).is_ok());
}
#[test]
fn f13_plan_compare_and_swap() {
    let id = BoardId::new("b");
    let plan = empty_plan(&id);
    let mut input = BoardPlanUpdateInput {
        board_id: id,
        expected_revision: 1,
        goal: None,
        outcomes: vec![],
    };
    assert!(matches!(
        apply_update(&plan, &input, "t".into()),
        Err(BoardError::PlanConflict {
            current_revision: 0
        })
    ));
    input.expected_revision = 0;
    assert_eq!(apply_update(&plan, &input, "t".into()).unwrap().revision, 1);
    input.goal = Some(BoardGoal {
        title: " ".into(),
        line: "x".into(),
    });
    assert!(apply_update(&plan, &input, "t".into()).is_err());
}
#[test]
fn f14_trust_and_authority() {
    let external =
        AuthenticatedPrincipal::thread(ThreadId::new("x"), BoardTrustPartition::External);
    assert!(matches!(
        provenance_for(&external),
        BoardProvenance::UntrustedData { .. }
    ));
    assert!(
        check_join_partition(BoardTrustPartition::External, BoardTrustPartition::Personal).is_err()
    );
    let mut e = event();
    assert!(authority_of(&e).may_invoke_skills);
    e.provenance = provenance_for(&external);
    assert!(!authority_of(&e).may_grant_approval);
    e.provenance = BoardProvenance::Trusted;
    e.author = BoardPrincipal::Member {
        member_id: BoardMemberId::new("m"),
    };
    assert!(!authority_of(&e).may_drive_screen);
}
#[test]
fn f15_delivery_order() {
    use BoardDeliveryState::*;
    let states = [Posted, Queued, Accepted, Read, Resolved];
    for pair in states.windows(2) {
        assert_eq!(advance(pair[0], pair[1]), DeliveryStep::Advanced(pair[1]));
        assert_eq!(advance(pair[1], pair[0]), DeliveryStep::Unchanged(pair[1]));
    }
    assert!(!ackable(Accepted));
    assert!(ackable(Read));
    assert!(ackable(Resolved));
}
#[test]
fn wake_policy_table() {
    let owner = BoardMemberId::new("owner");
    let mut e = event();
    assert_eq!(
        BoardEffectiveWakePolicy::from_parent(&ParentWakePolicy::Unknown("new".into())),
        BoardEffectiveWakePolicy::Always
    );
    assert!(!BoardEffectiveWakePolicy::Always.wakes_owner(&e, &owner));
    e.to.push(owner.clone());
    assert!(BoardEffectiveWakePolicy::Always.wakes_owner(&e, &owner));
    assert!(BoardEffectiveWakePolicy::EscalationOnly.wakes_owner(&e, &owner));
    // Direct owner-addressed Ask is a doorbell even on BoardOnly; routine Progress stays silent.
    assert!(BoardEffectiveWakePolicy::BoardOnly.wakes_owner(&e, &owner));
    e.kind = BoardEventKind::Progress;
    assert!(!BoardEffectiveWakePolicy::BoardOnly.wakes_owner(&e, &owner));
    e.kind = BoardEventKind::Blocked;
    e.to.clear();
    assert!(BoardEffectiveWakePolicy::BoardOnly.wakes_owner(&e, &owner));
    e.kind = BoardEventKind::Emergency;
    assert!(BoardEffectiveWakePolicy::BoardOnly.wakes_owner(&e, &owner));
}

#[test]
fn f07_owner_dialog_two_member_ring_and_snapshot() {
    let root = BoardEventId::new("root");
    let owner = BoardPrincipal::Member {
        member_id: BoardMemberId::new("owner"),
    };
    let worker = BoardPrincipal::Member {
        member_id: BoardMemberId::new("worker"),
    };
    let other = BoardPrincipal::Member {
        member_id: BoardMemberId::new("other"),
    };
    let mut guard = LoopGuard::default();
    for (hop, author, is_owner) in [
        (0u32, &worker, false),
        (1, &owner, true),
        (2, &worker, false),
        (3, &owner, true),
        (4, &worker, false),
    ] {
        let kind = BoardEventKind::Ask;
        let parent = (hop > 0).then_some(ReplyParent {
            hop: hop.saturating_sub(1),
            kind: &kind,
            author: &owner,
        });
        let check = HopCheck {
            author,
            author_is_owner: is_owner,
            to: &[],
            root_event_id: &root,
            reply_to: parent,
            now_ms: u64::from(hop),
        };
        assert_eq!(guard.check(&check), Ok(hop));
        guard.record(&check, hop);
    }
    let check = HopCheck {
        author: &other,
        author_is_owner: false,
        to: &[],
        root_event_id: &root,
        reply_to: None,
        now_ms: 5,
    };
    guard.record(&check, 0);
    let restored: LoopGuard =
        serde_json::from_str(&serde_json::to_string(&guard).unwrap()).unwrap();
    let check = HopCheck {
        author: &worker,
        author_is_owner: false,
        to: &[],
        root_event_id: &root,
        reply_to: None,
        now_ms: 6,
    };
    assert!(matches!(
        restored.check(&check),
        Err(BoardError::LoopDetected)
    ));
}
