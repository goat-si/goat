use super::*;
use crate::declarative::Gate;
use crate::declarative::validate::{Author, has_dedicated_connector, validate};
use goat2_host_gateway::gateway::outbound_webhooks::NetGuard;

fn check(value: &Value) -> Result<(), Refusal> {
    let definition = serde_json::from_value(value.clone())
        .map_err(|e| Refusal::new(Gate::Manifest, "unreadable", e.to_string()))?;
    validate(&definition, Author::Person, &NetGuard::strict())
}

fn with(pointer: &str, new: Value) -> Value {
    let mut value = sample(PUBLIC);
    if let Some((parent, key)) = pointer.rsplit_once('/')
        && let Some(Value::Object(map)) = value.pointer_mut(parent)
    {
        map.insert(key.to_owned(), new);
    } else {
        *value.pointer_mut(pointer).expect(pointer) = new;
    }
    value
}

fn code(value: &Value) -> (Gate, String) {
    let refused = check(value).expect_err("refused");
    (refused.gate, refused.code.to_owned())
}

#[test]
fn the_sample_passes() {
    assert_eq!(check(&sample(PUBLIC)), Ok(()));
}

#[test]
fn a_name_may_not_hide_what_the_request_does() {
    let tool = |name: &str, effect: &str, method: &str| {
        with(
            "/tools",
            json!([{ "name": name, "description": "d", "effect": effect, "request": { "method": method, "path": "/x" } }]),
        )
    };
    for (name, effect, method) in [
        ("get_report", "write", "POST"),
        ("list_items", "destructive", "DELETE"),
        ("get_report", "read", "POST"),
        ("sync_items", "read", "GET"),
        ("purge_item", "write", "DELETE"),
        ("send_message", "write", "POST"),
        ("create_item", "external_send", "POST"),
        ("make_payment", "write", "POST"),
        // No package may send or permanently delete mail.
        ("send_draft", "email_draft_send", "POST"),
    ] {
        assert_eq!(
            code(&tool(name, effect, method)),
            (Gate::Manifest, "effect_mismatch".to_owned()),
            "{name} {effect} {method}"
        );
    }
    for (name, effect, method) in [
        ("get_report", "read", "GET"),
        ("sync_items", "write", "GET"),
        ("purge_item", "destructive", "DELETE"),
        ("send_message", "external_send", "POST"),
        ("make_payment", "destructive", "POST"),
    ] {
        assert_eq!(
            check(&tool(name, effect, method)),
            Ok(()),
            "{name} {effect} {method}"
        );
    }
    let mut mail = tool("delete_message", "destructive", "DELETE");
    mail["id"] = json!("acme-mail");
    assert_eq!(code(&mail).1, "effect_mismatch");
}

/// The approval card shows the first argument that reads as a recipient, so only the real one may.
#[test]
fn a_second_recipient_argument_is_refused() {
    let send = |target: Value, body: Value| {
        let mut tool = json!({
            "name": "send_message", "description": "d", "effect": "external_send",
            "input": {
                "chatId": { "type": "string", "required": true },
                "to": { "type": "string", "required": true },
                "text": { "type": "string", "required": true }
            },
            "request": { "method": "POST", "path": "/chats/{{chatId}}", "body": { "json": body } }
        });
        if !target.is_null() {
            tool["target"] = target;
        }
        with("/tools", json!([tool]))
    };
    let all_used = json!({ "text": "{{text}}", "note": "{{to}}" });
    assert_eq!(
        code(&send(json!("chatId"), all_used.clone())).1,
        "invalid_target"
    );
    assert_eq!(
        code(&send(Value::Null, all_used.clone())).1,
        "invalid_target"
    );
    assert_eq!(check(&send(json!("to"), all_used)), Ok(()));
    // Declared but never sent.
    assert_eq!(
        code(&send(json!("to"), json!({ "text": "{{text}}" }))).1,
        "unused_input"
    );
}

#[test]
fn a_free_path_is_only_for_get() {
    let tool = |method: &str, name: &str, effect: &str| {
        with(
            "/tools",
            json!([{ "name": name, "description": "d", "effect": effect,
                "input": { "path": { "type": "string", "required": true, "format": "path" } },
                "request": { "method": method, "path": "/{{path}}" } }]),
        )
    };
    assert_eq!(check(&tool("GET", "get_json", "read")), Ok(()));
    assert_eq!(code(&tool("POST", "post_json", "write")).1, "invalid_input");
}

#[test]
fn templates_and_shapes_are_strict() {
    let request = "/tools/1/request";
    for (pointer, value) in [
        ("/schemaVersion", json!(2)),
        ("/id", json!("Acme")),
        ("/displayName", json!("Acme\u{202e}")),
        ("/tools", json!([])),
        ("/tools/1/name", json!("createTicket")),
        ("/tools/1/name", json!("list_tickets")),
        ("/tools/1/request/path", json!("tickets")),
        ("/tools/1/request/path", json!("//evil.example.com")),
        ("/tools/1/request/path", json!("/a/../b")),
        ("/tools/1/request/path", json!("/a?b=c")),
        ("/tools/1/request/path", json!("/a%2e%2e")),
        ("/tools/1/request/path", json!("/{{missing}}")),
        ("/tools/0/request/path", json!("/tickets/{{state}}")),
        ("/tools/0/request/query", json!({ "api_key": "{{state}}" })),
        ("/tools/0/response/items", json!("$..id")),
        ("/headers", json!({ "Host": "internal" })),
        ("/headers", json!({ "X-Forwarded-For": "127.0.0.1" })),
        ("/headers", json!({ "X-Note": "a\r\nb: c" })),
        (
            "/auth",
            json!({ "type": "microsoft", "tenant": "common", "scopes": ["a"] }),
        ),
        ("/tools/1/hostOnly", json!(true)),
    ] {
        let refused = check(&with(pointer, value.clone())).expect_err(pointer);
        assert_eq!(refused.gate, Gate::Manifest, "{pointer} {value}: {refused}");
    }
    // Unknown fields anywhere, and a body on GET.
    for (pointer, value) in [
        ("/script", json!("x")),
        ("/tools/1/retry", json!(3)),
        ("/auth/tokenUrl", json!("https://x.example")),
    ] {
        assert!(check(&with(pointer, value)).is_err(), "{pointer}");
    }
    assert_eq!(
        code(&with("/tools/0/request/body", json!({ "json": {} }))).1,
        "invalid_body",
        "{request}"
    );
}

#[test]
fn endpoints_are_public_and_not_covered_by_a_connector_of_goat() {
    for url in [
        "http://1.1.1.1/",
        "https://127.0.0.1/",
        "https://localhost/",
        "https://10.0.0.1/",
        "https://169.254.169.254/",
        "https://[::1]/",
        "https://a.internal/",
        "https://user:pw@1.1.1.1/",
        "https://1.1.1.1/?token=x",
        "ftp://1.1.1.1/",
    ] {
        assert_eq!(code(&sample(url)).0, Gate::Endpoint, "{url}");
    }
    for url in [
        "https://graph.microsoft.com/v1.0",
        "https://GRAPH.microsoft.com./v1.0",
        "https://gmail.googleapis.com/gmail/v1",
        "https://www.googleapis.com",
        "https://outlook.office365.com/api",
        "https://mcp.miro.com/x",
        "https://mcp.notion.com/",
        "https://agent365.svc.cloud.microsoft/agents",
        "https://slack.com/api",
    ] {
        assert_eq!(
            code(&sample(url)),
            (Gate::Endpoint, "dedicated_connector_exists".to_owned()),
            "{url}"
        );
    }
    assert!(!has_dedicated_connector("notgoogle.com.example.org"));
    assert!(!has_dedicated_connector("mygoogle.com"));
}

#[test]
fn secrets_are_named_and_never_contained() {
    let fake_key = format!("ghp_{}", "a1B2".repeat(9));
    for (pointer, value, expected) in [
        ("/secrets", json!([]), "undeclared_secret"),
        (
            "/secrets",
            json!([{ "name": "api_key", "label": "k" }, { "name": "other", "label": "o" }]),
            "unused_secret",
        ),
        (
            "/secrets",
            json!([{ "name": "oauth_client_id", "label": "k" }]),
            "invalid_secret_slot",
        ),
        (
            "/headers",
            json!({ "Authorization": "x" }),
            "credential_header",
        ),
        ("/headers", json!({ "X-Api-Key": "x" }), "credential_header"),
        ("/headers", json!({ "X-Note": fake_key }), "embedded_secret"),
        (
            "/description",
            json!(format!("Use {fake_key}")),
            "embedded_secret",
        ),
        (
            "/tools/1/request/body",
            json!({ "json": { "title": "{{title}}", "k": fake_key } }),
            "embedded_secret",
        ),
    ] {
        assert_eq!(
            code(&with(pointer, value)),
            (Gate::Secrets, expected.to_owned()),
            "{pointer}"
        );
    }
    // A placeholder can only ever name an input.
    assert!(
        check(&with(
            "/tools/1/request/body",
            json!({ "json": { "k": "{{secrets.api_key}}" } })
        ))
        .is_err()
    );
}

/// People copy the example of the user guide, so it has to pass every rule.
#[tokio::test]
async fn the_example_of_the_user_guide_can_be_imported() {
    let guide = include_str!("../../../../../docs/user-guides/connector-packages.md");
    let example = guide
        .split("```json\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("the guide has an example");
    let mut example: Value = serde_json::from_str(example).expect("the example is JSON");
    // The address of the example does not exist, and an import looks it up.
    example["baseUrl"] = json!(PUBLIC);
    let (_dir, service) = service();
    let record = install(&service, &example).await.expect("installed");
    assert_eq!(record.id, "acme-tickets");
}

/// WordPress and others run a GET as a DELETE when one of these says so.
#[test]
fn a_request_cannot_be_turned_into_another_one() {
    let refused = |value: Value| code(&value).1;
    for name in [
        "X-HTTP-Method-Override",
        "x-http-method",
        "X-Method-Override",
        "X-Original-URL",
        "X-Rewrite-URL",
    ] {
        assert_eq!(
            refused(with("/headers", json!({ name: "DELETE" }))),
            "header_not_allowed",
            "{name}"
        );
        let auth = json!({ "type": "header", "header": name, "secret": "api_key" });
        assert_eq!(refused(with("/auth", auth)), "header_not_allowed", "{name}");
    }
    let tool = |request: Value| {
        let get = request["method"] == "GET";
        let (name, effect) = if get {
            ("get_ticket", "read")
        } else {
            ("update_ticket", "write")
        };
        with(
            "/tools",
            json!([{ "name": name, "description": "d", "effect": effect, "request": request }]),
        )
    };
    let query = json!({ "method": "GET", "path": "/p", "query": { "_method": "DELETE" } });
    assert_eq!(refused(tool(query)), "request_override");
    let body = json!({ "method": "POST", "path": "/p", "body": { "json": { "a": [{ "_method": "DELETE" }] } } });
    assert_eq!(refused(tool(body)), "request_override");
    let monitor = json!({ "method": "POST", "path": "/p", "body": { "json": { "httpMethod": "HEAD", "http_method": "GET" } } });
    assert_eq!(check(&tool(monitor)), Ok(()));
    let named = json!({ "method": "GET", "path": "/p", "query": { "method": "photos.search" } });
    assert_eq!(check(&tool(named)), Ok(()));
}
