//! `host_status.poolMain` (W2-Pool multi-desktop Bot home) is additive: a host with the Pool off or
//! holding the main writes today's bytes, an older status reads as no Pool main, and an id a
//! `MachineRef` refuses is refused here too, on read and on write.
use goat2_contracts::*;

fn status(pool_main: Option<serde_json::Value>) -> serde_json::Value {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    if let Some(main) = pool_main {
        value["poolMain"] = main;
    }
    value
}

fn pool_main_of(frame: &HostFrame) -> Option<PoolMainBot> {
    let HostFrame::HostStatus { pool_main, .. } = frame else {
        panic!("host_status")
    };
    pool_main.clone()
}

#[test]
fn a_status_without_the_field_has_no_pool_main_and_writes_none() {
    let frame: HostFrame = serde_json::from_value(status(None)).unwrap();
    assert_eq!(pool_main_of(&frame), None);
    assert!(
        serde_json::to_value(&frame)
            .unwrap()
            .get("poolMain")
            .is_none()
    );
}

#[test]
fn the_pool_main_round_trips_and_validates_against_the_schema() {
    let input = status(Some(
        serde_json::json!({ "botId": "goat", "nodeId": "m-home.1" }),
    ));
    let frame: HostFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(
        pool_main_of(&frame),
        Some(PoolMainBot::new("goat", "m-home.1").unwrap())
    );
    assert_eq!(
        serde_json::to_value(&frame).unwrap()["poolMain"],
        input["poolMain"]
    );
    let schema = codegen::schema_value::<HostFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(validator.is_valid(&input));
    assert!(!validator.is_valid(&status(Some(serde_json::json!({ "botId": "goat" })))));
}

#[test]
fn ids_a_machine_ref_refuses_are_refused() {
    for main in [
        serde_json::json!({ "botId": "goat", "nodeId": "" }),
        serde_json::json!({ "botId": "goat", "nodeId": "bad id" }),
        serde_json::json!({ "botId": "goat", "nodeId": "m", "extra": 1 }),
        serde_json::Value::Null,
    ] {
        assert!(
            serde_json::from_value::<HostFrame>(status(Some(main.clone()))).is_err(),
            "{main}"
        );
    }
    assert_eq!(PoolMainBot::new("goat", "bad id"), None);
    assert_eq!(PoolMainBot::new(" ", "m-home"), None);
    let unsendable = PoolMainBot {
        bot_id: BotId::new("goat"),
        node_id: "bad id".into(),
    };
    assert!(serde_json::to_value(unsendable).is_err());
}
