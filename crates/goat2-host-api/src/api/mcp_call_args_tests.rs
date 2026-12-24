use goat2_contracts::bot::BotSessionCapabilities as Caps;
use serde_json::{Value, json};

use crate::{TaskCreateArgs, ThreadLaunchArgs};

const KEYS: [&str; 6] = [
    "personalMemory",
    "history",
    "contextAwareness",
    "personalSkills",
    "personalVaults",
    "chats",
];

fn launch(extra: Value) -> Result<ThreadLaunchArgs, String> {
    let mut args = json!({"title": "Lane"});
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(args).map_err(|e| e.to_string())
}

fn task(extra: Value) -> Result<TaskCreateArgs, String> {
    let mut args = json!({"task": "Work"});
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(args).map_err(|e| e.to_string())
}

/// Every subset of the six keys with every choice of values decodes to exactly what was written, and
/// each key left out is false: a partial object never grants what its caller did not write.
#[test]
fn omitted_capabilities_are_false_and_never_granted() {
    for state in 0..3_usize.pow(6) {
        let mut rest = state;
        let mut written = serde_json::Map::new();
        for key in KEYS {
            match rest % 3 {
                0 => {}
                1 => drop(written.insert(key.into(), json!(false))),
                _ => drop(written.insert(key.into(), json!(true))),
            }
            rest /= 3;
        }
        let given = Value::Object(written.clone());
        let decoded = launch(json!({ "capabilities": given.clone() })).unwrap();
        let caps = decoded.capabilities.expect("an object is a ceiling");
        let read = serde_json::to_value(caps).unwrap();
        for key in KEYS {
            let expected = written.get(key).cloned().unwrap_or(json!(false));
            assert_eq!(read[key], expected, "{key} of {given}");
        }
        assert_eq!(
            task(json!({ "capabilities": given })).unwrap().capabilities,
            Some(caps)
        );
    }
    assert_eq!(
        launch(json!({"capabilities": {}})).unwrap().capabilities,
        Some(Caps::NO_PERSONAL_CAPABILITIES)
    );
}

#[test]
fn unknown_and_malformed_capabilities_are_refused_and_absent_ones_stay_absent() {
    for bad in [
        json!({"personalMemory": true, "admin": true}),
        json!({"personal_memory": true}),
        json!({"history": "true"}),
        json!({"history": 1}),
        json!({"history": null}),
        json!([]),
        json!(true),
    ] {
        assert!(
            launch(json!({ "capabilities": bad.clone() })).is_err(),
            "{bad}"
        );
        assert!(
            task(json!({ "capabilities": bad.clone() })).is_err(),
            "{bad}"
        );
    }
    let error = launch(json!({"capabilities": {"admin": true}})).unwrap_err();
    assert!(
        error.contains("admin") && error.contains("personalMemory"),
        "{error}"
    );
    assert_eq!(launch(json!({})).unwrap().capabilities, None);
    assert_eq!(
        launch(json!({"capabilities": null})).unwrap().capabilities,
        None
    );
    // The stored and wire type stays strict: a truncated record is an error there.
    assert!(serde_json::from_value::<Caps>(json!({"history": true})).is_err());
}

#[test]
fn launch_options_take_a_map_as_the_list_it_stands_for() {
    let options = |options: Value| {
        launch(json!({"modelSelection": {"instanceId": "codex", "model": "m", "options": options}}))
            .map(|a| a.model_selection.unwrap().options)
    };
    let list =
        json!([{"id": "fastMode", "value": true}, {"id": "reasoningEffort", "value": "high"}]);
    assert_eq!(
        options(json!({"reasoningEffort": "high", "fastMode": true})).unwrap(),
        options(list).unwrap()
    );
    assert_eq!(options(json!({})).unwrap(), options(json!([])).unwrap());
    // The list is read as before: its order is kept.
    let kept = options(json!([{"id": "z", "value": "1"}, {"id": "a", "value": "2"}])).unwrap();
    let ids: Vec<_> = kept.unwrap().into_iter().map(|o| o.id).collect();
    assert_eq!(ids, ["z", "a"]);
    for bad in [
        json!({"": "high"}),
        json!({" ": "high"}),
        json!({"a": "x", " a ": "y"}),
        json!({"reasoningEffort": ""}),
        json!({"reasoningEffort": 3}),
        json!({"reasoningEffort": null}),
        json!({"reasoningEffort": {"value": "high"}}),
        json!("high"),
    ] {
        let error = options(bad.clone()).unwrap_err();
        assert!(error.contains("reasoningEffort"), "{bad}: {error}");
    }
}
