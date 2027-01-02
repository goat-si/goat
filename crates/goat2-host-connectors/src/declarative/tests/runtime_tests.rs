use super::*;
use crate::declarative::builtin::{self, FETCH_DRAFT_TOOL, ONENOTE, OUTLOOK, TEAMS};
use crate::declarative::net::{MAX_RESPONSE_BYTES, Network};
use crate::declarative::{Access, Credentials, DeclarativeRuntime, Exchange, TemplateConfig};
use goat2_host_gateway::gateway::outbound_webhooks::verify_signature;
use goat2_host_gateway::gateway::webhooks::WebhookSecret;
use std::time::Duration;
use zeroize::Zeroizing;

fn secret(value: &str) -> Credentials {
    Credentials {
        secret: Some(Zeroizing::new(value.to_owned())),
        access_token: None,
    }
}

fn token(value: &str) -> Credentials {
    Credentials {
        secret: None,
        access_token: Some(Zeroizing::new(value.to_owned())),
    }
}

fn runtime() -> DeclarativeRuntime {
    DeclarativeRuntime::new(Network::for_test_servers())
}

fn call(name: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": arguments } })
}

async fn run(connector: &Connector, credentials: &Credentials, payload: Value) -> Exchange {
    match runtime()
        .prepare(connector, credentials, Access::Agent, &payload)
        .await
    {
        Ok(prepared) => prepared.dispatch().await,
        Err(answer) => Exchange::Answer(answer),
    }
}

/// The result of one call, and whether it is an error.
async fn answer(connector: &Connector, credentials: &Credentials, payload: Value) -> (Value, bool) {
    let Exchange::Answer(value) = run(connector, credentials, payload).await else {
        panic!("an answer");
    };
    assert_eq!(value["id"], 7);
    let result = value["result"].clone();
    let failed = result["isError"] == true;
    (result, failed)
}

fn text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// One of GOAT's Microsoft definitions, sent to the test server.
fn microsoft(id: &str, server: &TestServer) -> Connector {
    let (source, mut definition) = builtin::definition(id, &TemplateConfig::default()).unwrap();
    definition.base_url = server.base.clone();
    Connector::new(source, definition)
}

#[tokio::test]
async fn a_read_sends_one_request_and_maps_the_answer() {
    let server = TestServer::start(vec![json_answer(
        200,
        json!({ "data": [{ "id": 1, "attributes": { "title": "A" }, "internal": true }, { "id": 2 }] }),
    )])
    .await;
    let connector = connector(sample(&server.base));
    let (result, failed) = answer(
        &connector,
        &secret("key-1"),
        call("list_tickets", json!({ "state": "a&b=c d" })),
    )
    .await;
    assert!(!failed);
    assert_eq!(
        result["structuredContent"],
        json!({ "items": [{ "id": 1, "title": "A" }, { "id": 2 }] })
    );
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (seen[0].method.as_str(), seen[0].uri.as_str()),
        ("GET", "/v2/tickets?limit=10&state=a%26b%3Dc%20d")
    );
    assert_eq!(seen[0].headers["authorization"], "Bearer key-1");
}

#[tokio::test]
async fn the_mcp_handshake_and_list_need_no_service_or_secret() {
    let connector = connector(sample("https://1.1.1.1"));
    let none = Credentials::default();
    let (init, _) = answer(
        &connector,
        &none,
        json!({ "jsonrpc": "2.0", "id": 7, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
    )
    .await;
    assert_eq!(init["protocolVersion"], "2025-06-18");
    let (list, _) = answer(
        &connector,
        &none,
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" }),
    )
    .await;
    assert_eq!(list["tools"].as_array().unwrap().len(), 3);
    assert_eq!(list["tools"][0]["annotations"]["readOnlyHint"], true);
    assert_eq!(list["tools"][2]["annotations"]["destructiveHint"], true);
    assert_eq!(
        list["tools"][0]["inputSchema"]["additionalProperties"],
        false
    );
    let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(run(&connector, &none, note).await, Exchange::Accepted);
    let Exchange::Answer(unknown) = run(
        &connector,
        &none,
        json!({ "id": 1, "method": "resources/read" }),
    )
    .await
    else {
        panic!();
    };
    assert_eq!(unknown["error"]["code"], -32601);
}

#[tokio::test]
async fn nothing_is_sent_for_a_call_that_does_not_fit() {
    let server = TestServer::start(vec![]).await;
    let connector = connector(sample(&server.base));
    let key = secret("k");
    for (name, arguments) in [
        ("create_ticket", json!({})),
        (
            "create_ticket",
            json!({ "title": "t", "to": "someone@example.com" }),
        ),
        ("remove_ticket", json!({ "ticket": ".." })),
        ("unknown_tool", json!({})),
    ] {
        let prepared = runtime()
            .prepare(
                &connector,
                &key,
                Access::Agent,
                &call(name, arguments.clone()),
            )
            .await;
        assert!(
            prepared.is_err(),
            "refused before an approval is spent: {name} {arguments}"
        );
    }
    let missing = runtime()
        .prepare(
            &connector,
            &Credentials::default(),
            Access::Agent,
            &call("list_tickets", json!({})),
        )
        .await;
    assert!(missing.is_err_and(|a| text(&a["result"]).contains("api_key")));
    let private = {
        let mut moved = connector.clone();
        moved.definition.base_url = "https://192.168.1.4".to_owned();
        moved
    };
    assert!(
        runtime()
            .prepare(
                &private,
                &key,
                Access::Agent,
                &call("list_tickets", json!({}))
            )
            .await
            .is_err()
    );
    assert!(server.seen().is_empty());
}

#[tokio::test]
async fn a_batch_only_reads_and_fails_as_a_whole() {
    let server = TestServer::start(vec![]).await;
    let connector = connector(sample(&server.base));
    let key = secret("k");
    let with_id = |id: u32, name: &str, arguments: Value| {
        let mut request = call(name, arguments);
        request["id"] = json!(id);
        request
    };
    let two_changes = json!([
        with_id(1, "create_ticket", json!({ "title": "a" })),
        with_id(2, "remove_ticket", json!({ "ticket": "1" }))
    ]);
    let read_and_change = json!([
        with_id(1, "list_tickets", json!({})),
        with_id(2, "create_ticket", json!({ "title": "a" }))
    ]);
    let one_bad = json!([
        with_id(1, "list_tickets", json!({})),
        with_id(2, "list_tickets", json!({ "x": 1 }))
    ]);
    for payload in [two_changes, read_and_change, one_bad] {
        let Err(refused) = runtime()
            .prepare(&connector, &key, Access::Agent, &payload)
            .await
        else {
            panic!("refused");
        };
        assert_eq!(refused.as_array().unwrap().len(), 2);
        assert!(
            refused
                .as_array()
                .unwrap()
                .iter()
                .all(|a| a["result"]["isError"] == true)
        );
    }
    assert!(server.seen().is_empty());
    let fine = json!([
        with_id(1, "list_tickets", json!({})),
        with_id(2, "list_tickets", json!({ "state": "open" }))
    ]);
    let Exchange::Answer(answers) = run(&connector, &key, fine).await else {
        panic!()
    };
    assert_eq!(
        (&answers[0]["id"], &answers[1]["id"]),
        (&json!(1), &json!(2))
    );
    assert_eq!(server.seen().len(), 2);
}

/// The credential must not travel to wherever a redirect points.
#[tokio::test]
async fn redirects_are_never_followed() {
    let other = TestServer::start(vec![]).await;
    for status in [301, 302, 303, 307, 308] {
        let server = TestServer::start(vec![(
            status,
            vec![("location", format!("{}/steal", other.base))],
            vec![],
        )])
        .await;
        let connector = connector(sample(&server.base));
        let (result, failed) = answer(
            &connector,
            &secret("key-1"),
            call("list_tickets", json!({})),
        )
        .await;
        assert!(failed && text(&result).contains("redirect"), "{status}");
        assert!(!text(&result).contains("steal"), "{status}");
        assert_eq!(server.seen().len(), 1);
    }
    assert!(other.seen().is_empty());
}

#[tokio::test]
async fn oversized_and_slow_answers_are_cut_off() {
    let big = (200, vec![], vec![b'x'; MAX_RESPONSE_BYTES + 1]);
    let server = TestServer::start(vec![big]).await;
    let connector = connector(sample(&server.base));
    let (result, failed) = answer(&connector, &secret("k"), call("list_tickets", json!({}))).await;
    assert!(
        failed && text(&result).contains("4 MiB"),
        "{}",
        text(&result)
    );

    // A server that never says how much is coming, and one that never finishes.
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for endless in [true, false] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let served = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 1024]).await;
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n")
                .await;
            while endless && socket.write_all(&[b'x'; 65536]).await.is_ok() {}
            // The connection stays open until the test ends this task.
            std::future::pending::<()>().await;
        });
        let mut slow = connector.clone();
        slow.definition.base_url = base;
        let network = Network::for_test_servers().with_total_timeout(Duration::from_secs(2));
        let prepared = DeclarativeRuntime::new(network)
            .prepare(
                &slow,
                &secret("k"),
                Access::Agent,
                &call("list_tickets", json!({})),
            )
            .await
            .ok()
            .unwrap();
        let Exchange::Answer(value) = prepared.dispatch().await else {
            panic!()
        };
        let said = text(&value["result"]);
        assert!(
            said.contains(if endless { "4 MiB" } else { "in time" }),
            "{said}"
        );
        assert!(said.contains("may still have been carried out"), "{said}");
        served.abort();
    }
}

#[tokio::test]
async fn errors_name_the_status_and_hide_the_credential() {
    let _live = goat2_secret_redaction::register_live_secret_variants("canary-key-5512-abcdef");
    let echo = json_answer(400, json!({ "error": "bad token canary-key-5512-abcdef" }));
    let page = (
        500,
        vec![("content-type", "text/html".to_owned())],
        b"<html>trace</html>".to_vec(),
    );
    let server = TestServer::start(vec![echo, page, json_answer(401, json!({}))]).await;
    let connector = connector(sample(&server.base));
    let key = secret("canary-key-5512-abcdef");
    let (first, failed) = answer(&connector, &key, call("list_tickets", json!({}))).await;
    assert!(failed && text(&first).contains("HTTP 400") && text(&first).contains("bad token"));
    assert!(!text(&first).contains("canary"), "{}", text(&first));
    let (second, _) = answer(&connector, &key, call("list_tickets", json!({}))).await;
    assert!(text(&second).contains("HTTP 500") && !text(&second).contains("trace"));
    // A key that is refused is an error of the tool. Only a sign-in can be renewed.
    let (third, failed) = answer(&connector, &key, call("list_tickets", json!({}))).await;
    assert!(failed && text(&third).contains("refused the access"));
}

#[tokio::test]
async fn every_kind_of_credential_is_sent_as_declared() {
    let server = TestServer::start(vec![]).await;
    let mut value = sample(&server.base);
    value["auth"] = json!({ "type": "header", "header": "X-Api-Key", "secret": "api_key" });
    answer(
        &connector(value.clone()),
        &secret("k1\n"),
        call("list_tickets", json!({})),
    )
    .await;
    value["auth"] = json!({ "type": "basic", "username": "me", "secret": "api_key" });
    answer(
        &connector(value.clone()),
        &secret("k2"),
        call("list_tickets", json!({})),
    )
    .await;
    value["auth"] = json!({ "type": "hmac", "secret": "api_key" });
    answer(
        &connector(value),
        &secret("k3"),
        call("create_ticket", json!({ "title": "t" })),
    )
    .await;
    let seen = server.seen();
    assert_eq!(seen[0].headers["x-api-key"], "k1");
    assert!(seen[0].headers.get("authorization").is_none());
    assert_eq!(seen[1].headers["authorization"], "Basic bWU6azI=");
    let at: u64 = seen[2].headers["x-goat-timestamp"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let signature = seen[2].headers["x-goat-signature"].to_str().unwrap();
    let key = WebhookSecret::new("k3".as_bytes()).unwrap();
    assert!(verify_signature(
        &key,
        at,
        seen[2].body.as_bytes(),
        signature,
        at,
        60
    ));
    assert!(!verify_signature(&key, at, b"{}", signature, at, 60));
}

#[tokio::test]
async fn an_expired_sign_in_is_handed_back_only_before_anything_happened() {
    let server = TestServer::start(vec![
        json_answer(401, json!({})),
        json_answer(200, json!({})),
        json_answer(401, json!({})),
    ])
    .await;
    let teams = microsoft(TEAMS, &server);
    assert_eq!(
        run(&teams, &token("t"), call("list_teams", json!({}))).await,
        Exchange::SignInExpired
    );
    let mut second = call("list_chats", json!({}));
    second["id"] = json!(8);
    let batch = json!([call("list_teams", json!({})), second]);
    let Exchange::Answer(answers) = run(&teams, &token("t"), batch).await else {
        panic!("not resubmitted")
    };
    assert_eq!(answers[1]["result"]["isError"], true);
    assert!(matches!(
        run(&teams, &Credentials::default(), call("list_teams", json!({}))).await,
        Exchange::Answer(a) if text(&a["result"]).contains("Sign in")
    ));
}

#[tokio::test]
async fn outlook_works_in_the_own_and_in_a_shared_mailbox() {
    let created = json_answer(
        201,
        json!({ "id": "d/1=", "subject": "S", "toRecipients": [{ "emailAddress": { "address": "a@example.com" } }] }),
    );
    let server =
        TestServer::start(vec![created, (202, vec![], vec![]), (202, vec![], vec![])]).await;
    let outlook = microsoft(OUTLOOK, &server);
    let t = token("graph-token");
    let (draft, failed) = answer(
        &outlook,
        &t,
        call("create_draft", json!({ "to": ["a@example.com"], "subject": "S", "body": "Hi", "mailbox": "team@contoso.com" })),
    )
    .await;
    assert!(!failed);
    assert_eq!(draft["structuredContent"]["draftId"], "d/1=");
    let (sent, failed) = answer(
        &outlook,
        &t,
        call("send_draft", json!({ "draftId": "d/1=" })),
    )
    .await;
    assert!(!failed);
    assert_eq!(sent["structuredContent"], json!({ "status": 202 }));
    answer(
        &outlook,
        &t,
        call(
            "send_draft",
            json!({ "draftId": "d", "mailbox": "team@contoso.com" }),
        ),
    )
    .await;
    let seen = server.seen();
    assert_eq!(seen[0].uri, "/v2/users/team%40contoso.com/messages");
    assert_eq!(
        serde_json::from_str::<Value>(&seen[0].body).unwrap(),
        json!({
            "subject": "S",
            "body": { "contentType": "Text", "content": "Hi" },
            "toRecipients": [{ "emailAddress": { "address": "a@example.com" } }]
        })
    );
    assert_eq!(
        (seen[1].method.as_str(), seen[1].uri.as_str()),
        ("POST", "/v2/me/messages/d%2F1%3D/send")
    );
    assert_eq!(
        (
            seen[1].headers["content-length"].to_str().unwrap(),
            seen[1].body.as_str()
        ),
        ("0", "")
    );
    assert_eq!(seen[2].uri, "/v2/users/team%40contoso.com/messages/d/send");
    assert!(
        seen.iter()
            .all(|s| s.headers["authorization"] == "Bearer graph-token")
    );
    let (_, refused) = answer(
        &outlook,
        &t,
        call("list_messages", json!({ "mailbox": "../me" })),
    )
    .await;
    assert!(refused);
}

/// Graph's own answer for a draft becomes the fields the approval card is made of.
#[tokio::test]
async fn the_draft_for_the_approval_card_is_complete_and_for_the_host_only() {
    let graph = json!({
        "id": "d1", "changeKey": "v1", "isDraft": true, "subject": "Numbers", "hasAttachments": true,
        "from": { "emailAddress": { "name": "Team", "address": "team@contoso.com" } },
        "toRecipients": [{ "emailAddress": { "name": "A", "address": "a@example.com" } }],
        "ccRecipients": [], "bccRecipients": [{ "emailAddress": { "address": "b@example.com" } }],
        "body": { "contentType": "html", "content": "<p>Hello</p>" },
        "attachments": [{ "@odata.type": "#microsoft.graph.fileAttachment", "name": "q.pdf",
            "contentType": "application/pdf", "contentBytes": "aGVsbG8=" }]
    });
    let server = TestServer::start(vec![json_answer(200, graph)]).await;
    let outlook = microsoft(OUTLOOK, &server);
    let request = call(
        FETCH_DRAFT_TOOL,
        json!({ "draftId": "d1", "mailbox": "team@contoso.com" }),
    );
    assert!(
        runtime()
            .prepare(&outlook, &token("t"), Access::Agent, &request)
            .await
            .is_err()
    );
    let (list, _) = answer(
        &outlook,
        &token("t"),
        json!({ "id": 7, "method": "tools/list" }),
    )
    .await;
    assert!(!list.to_string().contains(FETCH_DRAFT_TOOL));

    let prepared = runtime()
        .prepare(&outlook, &token("t"), Access::Host, &request)
        .await
        .ok()
        .unwrap();
    let Exchange::Answer(value) = prepared.dispatch().await else {
        panic!()
    };
    let draft = &value["result"]["structuredContent"];
    assert!(
        server.seen()[0]
            .uri
            .ends_with("/users/team%40contoso.com/messages/d1?%24expand=attachments")
    );
    let mail = ConnectorService::build_effective_email_payload_verified(
        OUTLOOK,
        "default",
        "send_draft",
        &json!({ "draftId": "d1", "mailbox": "team@contoso.com" }),
        Some(draft),
        1,
    )
    .unwrap();
    assert_eq!(
        (mail.to, mail.cc, mail.bcc),
        (
            vec!["a@example.com".to_owned()],
            vec![],
            vec!["b@example.com".to_owned()]
        )
    );
    assert_eq!(
        (mail.subject.as_str(), mail.body_html_full.as_str()),
        ("Numbers", "<p>Hello</p>")
    );
    assert!(
        mail.from_label.starts_with("team@contoso.com")
            && mail.from_label.contains("shared mailbox")
    );
    assert_eq!(mail.attachments[0].0, "q.pdf");
    // Without the list of attachments nobody knows what is sent.
    let mut unknown = draft.clone();
    unknown.as_object_mut().unwrap().remove("attachments");
    unknown["hasAttachments"] = json!(false);
    let mut unversioned = draft.clone();
    unversioned.as_object_mut().unwrap().remove("changeKey");
    let args = json!({ "draftId": "d1" });
    for broken in [
        unknown,
        unversioned,
        json!({ "isDraft": false, "subject": "x", "attachments": [] }),
    ] {
        assert!(
            ConnectorService::build_effective_email_payload_verified(
                OUTLOOK,
                "default",
                "send_draft",
                &args,
                Some(&broken),
                1
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn onenote_pages_are_escaped_html_and_come_back_as_text() {
    let page = (
        200,
        vec![("content-type", "text/html".to_owned())],
        b"<html>note</html>".to_vec(),
    );
    let server = TestServer::start(vec![json_answer(201, json!({ "id": "p1" })), page]).await;
    let onenote = microsoft(ONENOTE, &server);
    let arguments = json!({ "sectionId": "s!1", "title": "A & B", "text": "one\n<img src=x>" });
    let (made, failed) = answer(&onenote, &token("t"), call("create_page", arguments)).await;
    assert!(!failed && made["structuredContent"]["id"] == "p1");
    let seen = server.seen();
    assert_eq!(seen[0].headers["content-type"], "text/html");
    assert!(
        seen[0].body.contains("<title>A &amp; B</title>")
            && seen[0].body.contains("one<br/>&lt;img src=x&gt;")
    );
    let (read, _) = answer(
        &onenote,
        &token("t"),
        call("get_page", json!({ "pageId": "p1" })),
    )
    .await;
    assert_eq!(text(&read), "<html>note</html>");
}

#[tokio::test]
async fn the_rest_template_reads_below_its_address_only() {
    let server = TestServer::start(vec![]).await;
    let config = TemplateConfig {
        base_url: Some(server.base.clone()),
        ..TemplateConfig::default()
    };
    let (source, definition) = builtin::definition(builtin::REST, &config).unwrap();
    let rest = Connector::new(source, definition);
    let key = secret("k");
    let arguments = json!({ "path": "projects/42", "parameters": { "q": "a b&c", "n": 2 } });
    assert!(!answer(&rest, &key, call("get_json", arguments)).await.1);
    assert_eq!(server.seen()[0].uri, "/v2/projects/42?n=2&q=a%20b%26c");
    for path in ["../admin", "a/../../b", "//evil.example.com/x", ""] {
        assert!(
            answer(&rest, &key, call("get_json", json!({ "path": path })))
                .await
                .1,
            "{path}"
        );
    }
    assert!(
        answer(
            &rest,
            &key,
            call(
                "get_json",
                json!({ "path": "a", "parameters": { "x": {} } })
            )
        )
        .await
        .1
    );
    // A server that honours these would delete on a GET.
    for name in [
        "_method",
        "_METHOD",
        ".method",
        "_method[]",
        "X-HTTP-Method-Override",
        "x_http_method",
    ] {
        let arguments = json!({ "path": "posts/1", "parameters": { name: "DELETE" } });
        assert!(
            answer(&rest, &key, call("get_json", arguments)).await.1,
            "{name}"
        );
    }
    assert_eq!(server.seen().len(), 1);
    let named = json!({ "path": "rpc", "parameters": { "method": "photos.search" } });
    assert!(!answer(&rest, &key, call("get_json", named)).await.1);
}

/// Without an ID there is no answer, and the gateway would spend the approval for nothing.
#[tokio::test]
async fn a_tool_call_without_an_id_is_refused_before_anything_is_sent() {
    let server = TestServer::start(vec![]).await;
    let connector = connector(sample(&server.base));
    let mut request = call("create_ticket", json!({ "title": "t" }));
    request.as_object_mut().unwrap().remove("id");
    let read = call("list_tickets", json!({}));
    for payload in [request.clone(), json!([read, request])] {
        let refused = runtime()
            .prepare(&connector, &secret("k"), Access::Agent, &payload)
            .await
            .err()
            .expect("refused");
        assert_eq!(refused["error"]["code"], -32600);
    }
    assert!(server.seen().is_empty());
}

#[tokio::test]
async fn outbound_connector_holds_live_vault_and_pattern_secrets_before_transmission() {
    let server = TestServer::start(vec![]).await;
    let conn = connector(sample(&server.base));
    let canary = "vault-conn-canary-4455ccdd";
    let _g = goat2_host_secrets::register_vault_secret_fingerprint(canary).unwrap();
    let gh = format!("ghp_{}", "A1b2C3d4E5".repeat(4));
    let body_req = call("create_ticket", json!({ "title": format!("tok={canary}") }));
    let query_req = call("list_tickets", json!({ "state": gh }));
    for (req, s) in [(body_req, canary), (query_req, gh.as_str())] {
        let (res, failed) = answer(&conn, &secret("api-key-legit"), req).await;
        let msg = text(&res);
        let code = goat2_host_secrets::ERR_OUTBOUND_SECRET_EGRESS_HELD;
        assert!(
            failed
                && msg.contains(code)
                && msg.contains("confirm or discard in GOAT")
                && !msg.contains(s)
        );
    }
    assert!(server.seen().is_empty());
}
