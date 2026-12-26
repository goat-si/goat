use super::{Form, answer, questions, reply};
use serde_json::{Value, json};

fn form() -> Form {
    serde_json::from_value(json!({"id":"f1","sessionID":"child","fields":[{"key":"choice","type":"string","title":" Choose ","required":true,"options":[{"value":"native","label":" Display ","description":" Details "}]},{"key":"tags","type":"multiselect","options":[],"minItems":1},{"key":"free","type":"string","title":" "}]})).unwrap()
}

#[test]
fn questions_and_answers_keep_option_identity() {
    let form = form();
    let q = serde_json::to_value(questions(&form).unwrap()).unwrap();
    assert_eq!(
        q[0],
        json!({"id":"choice","header":"Choose","question":"Choose","options":[{"value":"native","label":"Display","description":"Details"}],"multiSelect":false,"allowCustomAnswer":false,"required":true})
    );
    assert_eq!(q[1]["required"], true);
    assert_eq!(q[2]["header"], "Question 3");
    let values = json!({"choice":["a","b"],"tags":[],"free":" "});
    assert_eq!(
        Value::Object(answer(&form, values.as_object().unwrap()).unwrap()),
        json!({"choice":"a, b","tags":[]})
    );
    assert_eq!(
        reply(&form, "accept", None, Some("native")).unwrap(),
        json!({"type":"reply","sessionID":"child","formID":"f1","answer":{"choice":"native"}})
    );
    assert_eq!(
        reply(&form, "cancel", None, None).unwrap()["type"],
        "cancel"
    );
    assert!(reply(&form, "answered", None, None).is_err());
    assert!(reply(&form, "resend", None, None).is_err());
}

#[test]
fn unsupported_fields_are_rejected() {
    for field in [
        json!({"key":"x","type":"external"}),
        json!({"key":"x","type":"select","options":[]}),
        json!({"key":"x","type":"date"}),
        json!({"key":"x","type":"boolean","hidden":true}),
        json!({"key":"x","type":"number","when":[{}]}),
        json!({"key":"x","type":"string","hidden":true}),
        json!({"key":"x","type":"multiselect","when":[{}]}),
    ] {
        let form: Form =
            serde_json::from_value(json!({"id":"f","sessionID":"s","fields":[field]})).unwrap();
        assert!(questions(&form).is_err());
        assert!(reply(&form, "answered", Some(&serde_json::Map::new()), None).is_err());
    }
}

fn standard_form() -> Form {
    serde_json::from_value(json!({"id":"f1","sessionID":"child","fields":[
        {"key":"env","type":"select","title":"Target","required":true,"options":[{"value":"prod","label":"Production"},{"value":"dev"}]},
        {"key":"ok","type":"boolean","title":"Deploy?"},
        {"key":"count","type":"number","title":"Replicas"},
        {"key":"port","type":"integer"}
    ]}))
    .unwrap()
}

fn answered(values: Value) -> Result<Value, String> {
    answer(&standard_form(), values.as_object().unwrap()).map(Value::Object)
}

#[test]
fn select_boolean_and_number_fields_are_asked() {
    let q = serde_json::to_value(questions(&standard_form()).unwrap()).unwrap();
    assert_eq!(q[0]["options"][0]["value"], "prod");
    assert_eq!(q[0]["multiSelect"], false);
    assert_eq!(q[0]["allowCustomAnswer"], false);
    assert_eq!(q[0]["required"], true);
    let pairs: Vec<_> = q[1]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| (o["label"].clone(), o["value"].clone()))
        .collect();
    assert_eq!(
        pairs,
        [(json!("Yes"), json!("true")), (json!("No"), json!("false"))]
    );
    assert_eq!(q[1]["allowCustomAnswer"], false);
    assert_eq!(q[2]["options"], json!([]));
    assert_eq!(q[2]["allowCustomAnswer"], true);
}

#[test]
fn select_boolean_and_number_answers_have_their_json_type() {
    assert_eq!(
        answered(json!({"env":["prod"],"ok":["true"],"count":[" 42 "]})).unwrap(),
        json!({"env":"prod","ok":true,"count":42})
    );
    assert_eq!(
        answered(json!({"env":"dev","ok":"No","count":"-1.5e2"})).unwrap(),
        json!({"env":"dev","ok":false,"count":-150.0})
    );
    assert_eq!(
        answered(json!({"env":"Production","ok":false,"count":3})).unwrap(),
        json!({"env":"prod","ok":false,"count":3})
    );
    assert_eq!(
        answered(json!({"env":"dev","port":"8080.0"})).unwrap(),
        json!({"env":"dev","port":8080})
    );
    // Left out when there is no answer: OpenCode decides whether the field was required.
    assert_eq!(
        answered(json!({"env":"dev","ok":"","count":[" "]})).unwrap(),
        json!({"env":"dev"})
    );
}

#[test]
fn an_answer_of_the_wrong_type_is_refused() {
    for wrong in [
        json!({"env":"staging"}),
        json!({"env":["prod","dev"]}),
        json!({"ok":"maybe"}),
        json!({"ok":1}),
        json!({"count":"many"}),
        json!({"count":"NaN"}),
        json!({"count":"inf"}),
        json!({"count":"1e999"}),
        json!({"count":true}),
        json!({"port":"80.5"}),
        json!({"port":"1e300"}),
        json!({"port":"9007199254740993"}),
    ] {
        assert!(answered(wrong.clone()).is_err(), "{wrong}");
    }
}
