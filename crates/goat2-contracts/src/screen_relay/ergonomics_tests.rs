use crate::screen_relay::ScreenTabRequest;
use serde_json::json;

fn tab() -> serde_json::Value {
    json!({"threadId":"t","tabId":"a","generation":1})
}

fn parse(value: serde_json::Value) -> Result<ScreenTabRequest, serde_json::Error> {
    serde_json::from_value(value)
}

#[test]
fn observe_query_round_trips_and_needs_one_field() {
    let wire = json!({"op":"observe","tabRef":tab(),"query":{"text":"Login","role":"button"}});
    let request = parse(wire.clone()).unwrap();
    let ScreenTabRequest::Observe {
        query: Some(query), ..
    } = &request
    else {
        panic!("observe with query: {request:?}")
    };
    assert_eq!(query.text.as_ref().map(|t| t.as_str()), Some("Login"));
    assert_eq!(serde_json::to_value(&request).unwrap(), wire);
    for bad in [
        json!({}),
        json!({"text":""}),
        json!({"text":null}),
        json!({"label":"x"}),
        json!("Login"),
    ] {
        assert!(
            parse(json!({"op":"observe","tabRef":tab(),"query":bad})).is_err(),
            "{bad} is refused"
        );
    }
}

#[test]
fn drag_carries_bounded_steps_and_path() {
    let wire = json!({"op":"drag","tabRef":tab(),
        "from":{"kind":"point","point":{"x":1,"y":2,"coordinateSpace":"css"}},
        "to":{"kind":"point","point":{"x":9,"y":2,"coordinateSpace":"css"}},
        "steps":12,
        "path":[{"x":1,"y":2},{"x":5,"y":6},{"x":9,"y":2}]});
    let request = parse(wire.clone()).unwrap();
    let ScreenTabRequest::Drag {
        steps: Some(steps),
        path: Some(path),
        ..
    } = &request
    else {
        panic!("drag with steps and path: {request:?}")
    };
    assert_eq!(steps.get(), 12);
    assert_eq!(path.points().len(), 3);
    assert_eq!(serde_json::to_value(&request).unwrap(), wire);
    let base = |extra: serde_json::Value| {
        let mut v = json!({"op":"drag","tabRef":tab(),
            "from":{"kind":"selector","selector":"#a"},"to":{"kind":"selector","selector":"#b"}});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    assert!(
        parse(base(json!({}))).is_ok(),
        "steps and path stay optional"
    );
    for bad in [
        json!({"steps":0}),
        json!({"steps":65}),
        json!({"steps":1.5}),
        json!({"path":[{"x":1,"y":1}]}),
        json!({"path":vec![json!({"x":1,"y":1}); 65]}),
    ] {
        assert!(parse(base(bad.clone())).is_err(), "{bad} is refused");
    }
}

#[test]
fn clear_storage_names_distinct_kinds_or_none() {
    let wire = json!({"op":"clear_storage","tabRef":tab(),"storages":["cookies","local_storage","indexed_db"]});
    let request = parse(wire.clone()).unwrap();
    let ScreenTabRequest::ClearStorage {
        storages: Some(kinds),
        ..
    } = &request
    else {
        panic!("clear_storage: {request:?}")
    };
    assert_eq!(kinds.kinds().len(), 3);
    assert_eq!(serde_json::to_value(&request).unwrap(), wire);
    assert!(parse(json!({"op":"clear_storage","tabRef":tab()})).is_ok());
    for bad in [
        json!([]),
        json!(["cookies", "cookies"]),
        json!(["passwords"]),
        json!(null),
    ] {
        assert!(
            parse(json!({"op":"clear_storage","tabRef":tab(),"storages":bad})).is_err(),
            "{bad} is refused"
        );
    }
}
