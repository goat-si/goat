use super::*;

fn auto() -> ControlState {
    ControlState {
        lineage: LineageId {
            n: 1,
            id: "00367b68-60ef-4499-831b-c9af71b92617".into(),
        },
        ..ControlState::default()
    }
}

fn apply(state: &mut ControlState, index: u64, cmd: Command) -> Response {
    state.apply(
        index,
        &ControlEntry::new(index, &cmd).from_lineage(state.lineage.clone()),
    )
}

fn initial() -> ControlState {
    let mut state = auto();
    assert_eq!(
        apply(
            &mut state,
            1,
            Command::SetHome {
                machine: "A".into()
            }
        ),
        Response::HomeSet
    );
    assert!(matches!(
        apply(
            &mut state,
            2,
            Command::PoolMainClaim {
                bot_id: "goat".into(),
                machine: "A".into(),
                node: 1
            }
        ),
        Response::PoolMain { won: true, .. }
    ));
    state
}

#[test]
fn auto_record_refuses_second_home_and_stand_in_before_initialization() {
    let mut state = initial();
    apply(
        &mut state,
        3,
        Command::SetHome {
            machine: "B".into(),
        },
    );
    assert_eq!(state.home.as_deref(), Some("A"));
    apply(
        &mut state,
        4,
        Command::PoolBrainAcquire {
            machine: "B".into(),
            node: 2,
            ttl_ms: 50,
            wall_ms: 4,
            waited_ms: 0,
        },
    );
    assert!(state.pool.brain_lease.is_none());
}

#[test]
fn auto_record_applies_version_four_hub() {
    let mut state = initial();
    let entry = ControlEntry {
        v: 4,
        at_ms: 3,
        origin: Some(state.lineage.clone()),
        cmd: serde_json::json!({"type":"hub","command":{"type":"initialize","owner":"A","node":1,"roster":{"A/goat":"goat"}}}),
    };
    let response = state.apply(3, &entry);
    assert_eq!(
        serde_json::to_value(response).unwrap()["type"],
        "hubApplied"
    );
    assert_eq!(serde_json::to_value(state).unwrap()["hub"]["owner"], "A");
}

#[path = "hub_transfer_tests.rs"]
mod transfer;
