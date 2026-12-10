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
        json!({"key":"x","type":"number"}),
        json!({"key":"x","type":"string","hidden":true}),
        json!({"key":"x","type":"multiselect","when":[{}]}),
    ] {
        let form: Form =
            serde_json::from_value(json!({"id":"f","sessionID":"s","fields":[field]})).unwrap();
        assert!(questions(&form).is_err());
        assert!(reply(&form, "answered", Some(&serde_json::Map::new()), None).is_err());
    }
}
