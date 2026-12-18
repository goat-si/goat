//! The P3-C parity cases run as steps on one relay each: endpoints, admission, revocations, meter, quotas, traffic.

use serde_json::{Value, json};

use super::{H1, jws};
use crate::p3c_support::NOW;

pub(crate) fn steps(id: &str, server: Value, steps: Vec<Value>) -> Value {
    json!({"id": id, "kind": "steps", "server": server, "steps": steps})
}

fn http(op: &str, method: &str, target: &str, headers: Value, body: &str) -> Value {
    json!({"op": op, "method": method, "target": target, "headers": headers, "body": body})
}

pub fn step_cases(cases: &mut Vec<Value>) {
    let n = NOW;
    let adm = json!([["Authorization", "Bearer adm"]]);
    let srv = json!({"now": n, "admin": "adm", "stream": "str", "ent": {}});
    let str_h = |extra: &[(&str, &str)]| {
        let mut v = vec![json!(["Authorization", "Bearer str"])];
        v.extend(extra.iter().map(|(k, x)| json!([k, x])));
        Value::Array(v)
    };
    cases.push(steps("rev_push", srv.clone(), vec![
        http("push", "POST", "/revocations/push", json!([]), r#"{"jti":"j"}"#),
        http("push", "POST", "/revocations/push", json!([["Authorization", "Bearer nope"]]), r#"{"jti":"j"}"#),
        http("push", "GET", "/revocations/push", adm.clone(), ""),
        http("push", "POST", "/revocations/push", json!([["Authorization", "Bearer adm"], ["X-GOAT-Revocation-Authorization", ""]]), r#"{"jti":"j"}"#),
        http("push", "POST", "/revocations/push", adm.clone(), &format!(r#"{{"jti":"{}"}}"#, "x".repeat(8200))),
        http("push", "POST", "/revocations/push", adm.clone(), "{"),
        http("push", "POST", "/revocations/push", adm.clone(), r#"{"jti":" ","reason":"x"}"#),
        http("push", "POST", "/revocations/push", adm.clone(), r#"{"jti":"j","expiresAt":"2000-01-01T00:00:00Z"}"#),
        http("push", "POST", "/revocations/push", adm.clone(), r#"{"jti":"j","expiresAt":"2030-01-01T00:00:0\u0030Z"}"#),
        http("push", "POST", "/revocations/push", adm.clone(), "{\"JTI\":\" j1 \",\"reason\":\" r\\u0007x\\n<&> \",\"eventId\":9,\"epoch\":\"e\"}"),
        http("push", "POST", "/revocations/push", adm.clone(), r#"{"sub":"acct-1","revokedAt":"2030-01-01T00:00:00Z","expiresAt":null}"#),
        http("push", "POST", "/revocations/push", adm.clone(), r#"{"nodeId":"n1","revokedAt":"2025-12-31T23:00:00.5+01:00","expiresAt":"2099-01-01T00:00:00Z"}"#),
        http("push", "POST", "/revocations/push", adm.clone(), r#"{"jti":"j1","sub":"acct-1"}"#),
        http("push", "POST", "/revocations/push", adm.clone(), r#"{"eventId":-1,"jti":"x"}"#),
        json!({"op": "is_revoked", "token": "j1"}),
        json!({"op": "is_revoked", "account": "acct-1", "at": n}),
        json!({"op": "is_revoked", "account": "acct-1", "at": n + 1}),
        json!({"op": "is_revoked", "nodeId": "n1"}),
        http("stream", "GET", "/revocations/stream", str_h(&[]), ""),
        http("stream", "GET", "/revocations/stream", str_h(&[("Last-Event-ID", "$EPOCH:2")]), ""),
        http("stream", "GET", "/revocations/stream?after=3", str_h(&[("Accept", "text/event-stream")]), ""),
        http("stream", "GET", "/revocations/stream?after=other:3", str_h(&[]), ""),
        http("stream", "GET", "/revocations/stream", str_h(&[("Last-Event-ID", "99")]), ""),
        http("stream", "GET", "/revocations/stream", adm.clone(), ""),
        http("stream", "POST", "/revocations/stream", str_h(&[]), ""),
        http("stream", "GET", "/revocations/stream", json!([]), ""),
        json!({"op": "count", "role": "client", "admitted": true}),
        json!({"op": "count", "role": "tunnel", "admitted": false}),
        http("observe", "GET", "/entitlement/observe", adm.clone(), ""),
        http("observe", "POST", "/entitlement/observe", adm.clone(), ""),
        json!({"op": "advance", "secs": 25 * 3600}),
        http("stream", "GET", "/revocations/stream", str_h(&[]), ""),
    ]));
    cases.push(steps(
        "rev_tokens",
        json!({"now": n, "admin": "same", "stream": "same", "maxRevocations": 2}),
        vec![
            http(
                "stream",
                "GET",
                "/revocations/stream",
                json!([["Authorization", "Bearer same"]]),
                "",
            ),
            http(
                "push",
                "POST",
                "/revocations/push",
                json!([["Authorization", "Bearer same"]]),
                r#"{"jti":"a"}"#,
            ),
            http(
                "push",
                "POST",
                "/revocations/push",
                json!([["Authorization", "Bearer same"]]),
                r#"{"jti":"b","sub":"c"}"#,
            ),
            http(
                "push",
                "POST",
                "/revocations/push",
                json!([["Authorization", "Bearer same"]]),
                r#"{"jti":"a","reason":"again"}"#,
            ),
            http(
                "push",
                "POST",
                "/revocations/push",
                json!([["Authorization", "Bearer same"]]),
                r#"{"jti":"b"}"#,
            ),
        ],
    ));
    cases.push(steps(
        "rev_unset",
        json!({"now": n}),
        vec![
            http(
                "push",
                "POST",
                "/revocations/push",
                adm.clone(),
                r#"{"jti":"a"}"#,
            ),
            http("stream", "GET", "/revocations/stream", adm.clone(), ""),
            http("get", "GET", "/owner-slot?accountId=a", adm.clone(), ""),
            http("observe", "GET", "/entitlement/observe", adm.clone(), ""),
        ],
    ));
    let claim = |body: &str| {
        http(
            "claim",
            "POST",
            "/owner-slot/claim",
            json!([["Authorization", "Bearer adm"]]),
            body,
        )
    };
    let transfer = |body: &str| {
        http(
            "transfer",
            "POST",
            "/owner-slot/transfer",
            json!([["Authorization", "Bearer adm"]]),
            body,
        )
    };
    let get = |q: &str| {
        http(
            "get",
            "GET",
            &format!("/owner-slot{q}"),
            json!([["Authorization", "Bearer adm"]]),
            "",
        )
    };
    let many = "&".repeat(10_000);
    let at_limit = "&".repeat(9_999);
    let auth = || json!([["Authorization", "Bearer adm"]]);
    cases.push(steps(
        "owner_slot_queries",
        json!({"now": n, "admin": "adm", "stream": "str"}),
        vec![
            http(
                "claim",
                "POST",
                "/owner-slot/claim",
                auth(),
                r#"{"accountId":"\ufffd","lineageId":"L","generation":1}"#,
            ),
            http(
                "claim",
                "POST",
                "/owner-slot/claim",
                auth(),
                r#"{"accountId":"a","lineageId":"L","generation":1}"#,
            ),
            http("get", "GET", "/owner-slot?accountId=%FF", auth(), ""),
            http(
                "get",
                "GET",
                "/owner-slot?accountId=%FF&accountId=%EF%BF%BD",
                auth(),
                "",
            ),
            http("get", "GET", "/owner-slot?accountId=%EF%BF%BD", auth(), ""),
            http("get", "GET", "/owner-slot?accountId=%20%FF%20", auth(), ""),
            http(
                "get",
                "GET",
                &format!("/owner-slot?accountId=a{many}"),
                auth(),
                "",
            ),
            http(
                "get",
                "GET",
                &format!("/owner-slot?accountId=a{at_limit}"),
                auth(),
                "",
            ),
            http(
                "push",
                "POST",
                "/revocations/push",
                auth(),
                r#"{"jti":"x"}"#,
            ),
            http(
                "stream",
                "GET",
                &format!("/revocations/stream?after=1{many}"),
                json!([["Authorization", "Bearer str"]]),
                "",
            ),
            http(
                "stream",
                "GET",
                &format!("/revocations/stream?after=1{at_limit}"),
                json!([["Authorization", "Bearer str"]]),
                "",
            ),
        ],
    ));
    cases.push(steps("owner_slots", json!({"now": n, "admin": "adm", "maxOwnerSlots": 2}), vec![
        http("claim", "POST", "/owner-slot/claim", json!([]), "{}"),
        http("claim", "GET", "/owner-slot/claim", adm.clone(), ""),
        claim("nope"),
        claim(r#"{"accountId":"a","lineageId":"L1","generation":0}"#),
        claim(r#"{"accountId":" a ","lineageId":"L1","generation":2,"ownerNodeId":"n<1>"}"#),
        claim(r#"{"accountId":"a","lineageId":"L2","generation":9}"#),
        claim(r#"{"accountId":"a","lineageId":"L1","generation":1}"#),
        claim(r#"{"accountId":"a","lineageId":"L1","generation":3,"updatedAt":"2025-01-01T00:00:00+02:00"}"#),
        get("?accountId=a"),
        get("?accountId=%20"),
        get("?accountId=zz"),
        get(""),
        http("get", "POST", "/owner-slot?accountId=a", adm.clone(), ""),
        transfer(r#"{"accountId":"a","fromLineageId":"L9","next":{"lineageId":"L2","generation":4}}"#),
        transfer(r#"{"accountId":"a","fromLineageId":"L1","next":{"lineageId":"L2","generation":3}}"#),
        transfer(r#"{"accountId":"a","fromLineageId":"L1","next":{"accountId":"b","lineageId":"L2","generation":4}}"#),
        transfer(r#"{"accountId":"a","fromLineageId":"L1","next":{"lineageId":"L2"},"next":{"generation":4,"expiresAt":"2026-01-01T00:01:00Z"}}"#),
        transfer(r#"{"accountId":"zz","fromLineageId":"L1","next":{"lineageId":"L2","generation":4}}"#),
        transfer(r#"{"accountId":"","fromLineageId":"L1","next":null}"#),
        claim(r#"{"accountId":"b","lineageId":"L1","generation":1,"expiresAt":"2026-01-01T00:00:00Z"}"#),
        claim(r#"{"accountId":"b","lineageId":"L1","generation":1,"expiresAt":"2099-01-01T00:00:00Z"}"#),
        claim(r#"{"accountId":"c","lineageId":"L1","generation":1}"#),
        json!({"op": "advance", "secs": 61}),
        get("?accountId=a"),
        claim(r#"{"accountId":"a","lineageId":"L3","generation":4}"#),
        claim(r#"{"accountId":"a","lineageId":"L3","generation":5}"#),
        claim(r#"{"accountId":"c","lineageId":"L1","generation":1}"#),
    ]));
    let tok = |payload: &str| {
        jws(
            H1,
            &payload
                .replace("NOW", &n.to_string())
                .replace("EXP", &(n + 3600).to_string()),
            Some(1),
        )
    };
    let good = tok(
        r#"{"accountId":"acct-1","relayAllowed":true,"scopes":["client"],"iat":NOW,"exp":EXP,"browserWorkspace":true}"#,
    );
    let node = "abcdefghijklmnopqrstuvwxyz";
    let node2 = "bbcdefghijklmnopqrstuvwxyz";
    let post = |origin: &str, auth: &str, ctype: &str, body: &str| {
        http(
            "ticket",
            "POST",
            "/v2/ws-ticket",
            json!([
                ["Origin", origin],
                ["Authorization", auth],
                ["Content-Type", ctype]
            ]),
            body,
        )
    };
    let app = "https://app.trygoat.ai";
    let body = format!(r#"{{"nodeId":"{node}"}}"#);
    let bearer = format!("Bearer {good}");
    let consume = |role: &str, nid: &str, extra: Value| {
        let mut h = vec![json!([
            "Sec-WebSocket-Protocol",
            "pen-v2, pen-ticket.$TICKET"
        ])];
        h.extend(extra.as_array().unwrap().iter().cloned());
        json!({"op": "consume", "role": role, "nodeId": nid, "headers": h})
    };
    let tsrv = json!({"now": n, "tunnel": true, "ent": {}, "maxTicketsPerAcct": 2, "ticketBurst": 30, "admin": "adm"});
    cases.push(steps("ws_ticket", tsrv.clone(), vec![
        http("ticket", "OPTIONS", "/v2/ws-ticket", json!([["Origin", app]]), ""),
        http("ticket", "OPTIONS", "/v2/ws-ticket", json!([["Origin", "https://evil.test"]]), ""),
        http("ticket", "GET", "/v2/ws-ticket", json!([["Origin", app]]), ""),
        http("ticket", "POST", "/v2/ws-ticket?token=x", json!([["Origin", app]]), ""),
        http("ticket", "POST", "/v2/ws-ticket?", json!([["Origin", app]]), ""),
        post(app, "Basic x", "application/json", &body),
        post(app, "Bearer nope", "application/json", &body),
        post(app, &format!("Bearer {}", tok(r#"{"accountId":"a","exp":EXP}"#)), "application/json", &body),
        post(app, &format!("Bearer {}", tok(r#"{"accountId":"a","relayAllowed":true,"scopes":["push"],"exp":EXP}"#)), "application/json", &body),
        post(app, &format!("Bearer {}", tok(r#"{"accountId":"a","relayAllowed":true,"allowProxy":true,"exp":EXP}"#)), "application/json", &body),
        post(app, &bearer, "text/plain", &body),
        post(app, &bearer, "application/json; charset", &body),
        post(app, &bearer, "Application/JSON ; charset=\"utf-8\"", r#"{"nodeId":"bad"}"#),
        post(app, &bearer, "application/json", r#"{"nodeId":"x","extra":1}"#),
        post(app, &bearer, "application/json", r#"{"NODEID":"abcdefghijklmnopqrstuvwxyz","allow_proxy":true}"#),
        post(app, &bearer, "application/json", r#"{"nodeId":"abcdefghijklmnopqrstuvwxyz"} {}"#),
        post(app, &bearer, "application/json", "null"),
        post(app, &bearer, "application/json", &format!("{body}{}", " ".repeat(4100))),
        post(app, &bearer, "application/json", &body),
        consume("tunnel", node, json!([["Origin", app]])),
        consume("tunnel", node, json!([])),
        post(app, &bearer, "application/json", &body),
        consume("client", node, json!([])),
        post(app, &bearer, "application/json", &body),
        consume("tunnel", node2, json!([])),
        post(app, &bearer, "application/json", &body),
        consume("tunnel", node, json!([["Origin", "https://nightly.app.trygoat.ai"]])),
        post(app, &bearer, "application/json", &body),
        json!({"op": "advance", "secs": 30}),
        consume("tunnel", node, json!([])),
        post(app, &bearer, "application/json", &body),
        post(app, &bearer, "application/json", &body),
        post(app, &bearer, "application/json", &body),
        json!({"op": "consume", "role": "tunnel", "nodeId": node, "query": "jwt=1", "headers": []}),
        json!({"op": "consume", "role": "tunnel", "nodeId": node, "headers": [["Sec-WebSocket-Protocol", "pen-ticket.a, pen-ticket.b"]]}),
        json!({"op": "consume", "role": "tunnel", "nodeId": node, "headers": [["Sec-WebSocket-Protocol", "pen-v2"], ["Authorization", bearer.clone()]]}),
        json!({"op": "ent_revoke", "role": "account", "value": "acct-1"}),
        post(app, &bearer, "application/json", &body),
    ]));
    cases.push(steps("ws_ticket_limits", json!({"now": n, "tunnel": true, "ent": {}, "ticketBurst": 2, "ticketRate": 1,
        "browserWs": true, "origins": ["https://x.test"], "ticketTTLSecs": 5, "requireEnt": true}), vec![
        post("https://x.test", &format!("Bearer {}", tok(r#"{"accountId":"a","relayAllowed":true,"nodeId":"bbcdefghijklmnopqrstuvwxyz","exp":EXP}"#)), "application/json", &body),
        post("https://x.test", &bearer, "application/json", &body),
        post("https://x.test", &bearer, "application/json", &body),
        json!({"op": "advance", "secs": 1}),
        post(app, &bearer, "application/json", &body),
        post("https://x.test", &bearer, "application/json", &body),
    ]));
    cases.push(steps(
        "ws_ticket_off",
        json!({"now": n, "ent": {}}),
        vec![http(
            "ticket",
            "OPTIONS",
            "/v2/ws-ticket",
            json!([["Origin", app]]),
            "",
        )],
    ));
    let ah = |t: &str| json!([["Authorization", format!("Bearer {t}")]]);
    let up = tok(
        r#"{"accountId":"a","relayAllowed":true,"nodeId":"abcdefghijklmnopqrstuvwxyz","scopes":["uplink"],"iat":NOW,"exp":EXP}"#,
    );
    let legacy = tok(
        r#"{"accountId":"a","relayAllowed":true,"nodeId":"abcdefghijklmnopqrstuvwxyz","exp":EXP}"#,
    );
    let phone =
        tok(r#"{"accountId":"a","relayAllowed":true,"scopes":["client","control"],"exp":EXP}"#);
    let onboard =
        tok(r#"{"accountId":"a","nodeId":"n","scopes":["onboarding"],"iat":NOW,"exp":EXP}"#);
    let aud = tok(r#"{"accountId":"a","relayAllowed":true,"aud":"wss://other.test","exp":EXP}"#);
    let admission = |id: &str, server: Value| {
        steps(
            id,
            server,
            vec![
                json!({"op": "admit_client", "headers": []}),
                json!({"op": "admit_client", "headers": ah("junk")}),
                json!({"op": "admit_client", "headers": ah(&phone)}),
                json!({"op": "admit_client", "headers": [["X-Pen-Entitlement", up.clone()]]}),
                json!({"op": "admit_client", "headers": ah(&legacy)}),
                json!({"op": "admit_client", "headers": ah(&onboard)}),
                json!({"op": "admit_client", "headers": ah(&aud)}),
                json!({"op": "admit_uplink", "nodeId": node, "headers": []}),
                json!({"op": "admit_uplink", "nodeId": node, "headers": ah(&up)}),
                json!({"op": "admit_uplink", "nodeId": node2, "headers": ah(&up)}),
                json!({"op": "admit_uplink", "nodeId": node, "headers": ah(&legacy)}),
                json!({"op": "admit_uplink", "nodeId": node, "headers": ah(&phone)}),
                json!({"op": "admit_uplink", "nodeId": node, "headers": ah(&onboard)}),
                json!({"op": "verify", "token": aud.clone(), "value": "wss://relay.test"}),
                json!({"op": "verify", "token": aud.clone(), "value": ""}),
                json!({"op": "ent_revoke", "role": "node", "value": node, "at": n - 1}),
                json!({"op": "admit_uplink", "nodeId": node, "headers": ah(&up)}),
                json!({"op": "ent_revoke", "role": "node", "value": node}),
                json!({"op": "admit_uplink", "nodeId": node, "headers": ah(&up)}),
                json!({"op": "revoke", "body": r#"{"sub":"a"}"#}),
                json!({"op": "admit_client", "headers": ah(&phone)}),
                json!({"op": "revoke", "body": "{}"}),
                json!({"op": "ent_revoke", "role": "jti", "value": "j", "until": n - 1}),
            ],
        )
    };
    cases.push(admission(
        "admit_open",
        json!({"now": n, "origin": "wss://relay.test", "ent": {}}),
    ));
    cases.push(admission(
        "admit_required",
        json!({"now": n, "origin": "wss://relay.test", "ent": {}, "requireEnt": true}),
    ));
    cases.push(admission(
        "admit_mesh",
        json!({"now": n, "origin": "wss://relay.test", "ent": {"room": "r1"}, "requireEnt": true}),
    ));
    cases.push(admission(
        "admit_no_verifier",
        json!({"now": n, "requireEnt": true}),
    ));
    let jti_tok = tok(r#"{"accountId":"z","jti":"J1","relayAllowed":true,"iat":NOW,"exp":EXP}"#);
    cases.push(steps("ent_revocations", json!({"now": n, "ent": {"maxRev": 1}}), vec![
        json!({"op": "ent_revoke", "role": "jti", "value": "J1", "until": n + 10}),
        json!({"op": "verify", "token": jti_tok.clone()}),
        json!({"op": "ent_revoke", "role": "jti", "value": "J2"}),
        json!({"op": "verify", "token": jti_tok.clone()}),
        json!({"op": "ent_revoke", "role": "account", "value": "z", "at": n + 5, "until": n + 100}),
        json!({"op": "verify", "token": jti_tok.clone()}),
        json!({"op": "advance", "secs": 100}),
        json!({"op": "verify", "token": jti_tok.clone()}),
    ]));
    let ent = |v: Value| v;
    cases.push(steps("meter", json!({"now": n, "meter": {"Cap": 1000, "ControlRate": 10, "ControlBurst": 100}, "maxAccounts": 2,
        "trafficNodes": [node]}), vec![
        json!({"op": "bind", "room": 1, "nodeId": node, "ent": null}),
        json!({"op": "admit", "room": 1, "control": false}),
        json!({"op": "charge", "room": 1, "sock": "c", "control": true, "n": 150, "toNode": true}),
        json!({"op": "charge", "room": 1, "sock": "c", "control": true, "n": 20, "toNode": false}),
        json!({"op": "usage", "account": node}),
        json!({"op": "fits", "room": 1, "n": 900, "control": false}),
        json!({"op": "charge", "room": 1, "sock": "m", "control": false, "n": 900, "toNode": false}),
        json!({"op": "fits", "room": 1, "n": 1, "control": false}),
        json!({"op": "fits", "room": 1, "n": 1, "control": true}),
        json!({"op": "fits", "room": 1, "n": 0, "control": false}),
        json!({"op": "admit", "room": 1, "control": false}),
        json!({"op": "admit", "room": 1, "control": true}),
        json!({"op": "usage", "account": format!("node:{node}")}),
        json!({"op": "write"}),
        json!({"op": "advance", "secs": 5}),
        json!({"op": "write"}),
        json!({"op": "bind", "room": 2, "nodeId": node2, "ent": ent(json!({"accountId": "acct-9", "capBytes": 50, "controlBurst": 7}))}),
        json!({"op": "admit", "room": 2, "control": false}),
        json!({"op": "charge", "room": 2, "sock": "x", "control": false, "n": 60, "toNode": true}),
        json!({"op": "admit", "room": 2, "control": false}),
        json!({"op": "bind", "room": 2, "nodeId": node2, "ent": ent(json!({"accountId": "acct-9", "tier": "Ultra"}))}),
        json!({"op": "admit", "room": 2, "control": false}),
        json!({"op": "bind", "room": 3, "nodeId": "ccc", "ent": null}),
        json!({"op": "admit", "room": 3, "control": false}),
        json!({"op": "admit", "room": 3, "control": true}),
        json!({"op": "usage", "account": "acct-9"}),
        json!({"op": "advance", "secs": 31 * 86400}),
        json!({"op": "usage", "account": node}),
        json!({"op": "drop", "room": 1}),
        json!({"op": "write"}),
        json!({"op": "bind", "room": 2, "nodeId": node2, "ent": null}),
        json!({"op": "write"}),
        json!({"op": "tstop"}),
    ]));
    let state = |accounts: &str| format!(r#"{{"v":2,"accounts":[{accounts}]}}"#);
    let restores: Vec<(&str, String)> = vec![
        ("ok", state(&format!(r#"{{"id":"acct:a","month":"2026-01","day":20454,"used":9,"tokens":250.75,"refilledMs":{}}},{{"id":"{node}","month":"2025-12","day":20400,"used":0,"tokens":1,"refilledMs":0}}"#, (n + 99) * 1000))),
        ("legacy_ids", state(r#"{"ID":"abc","Month":"2026-01","used":1,"tokens":3},{"id":"node:abcdefghijklmnopqrstuvwxyz","month":"2026-01","used":2,"tokens":0.5,"day":-0}"#)),
        ("version", r#"{"v":3,"accounts":[]}"#.into()),
        ("not_json", "{".into()),
        ("trailing", r#"{"v":2} x"#.into()),
        ("bad_id", state(r#"{"id":"ab"}"#)),
        ("bad_node", state(r#"{"id":"node:ab"}"#)),
        ("twice", state(r#"{"id":"abc","month":"2026-01"},{"id":"acct:abc","month":"2026-01"}"#)),
        ("bad_month", state(r#"{"id":"abc","month":"2026-13"}"#)),
        ("neg_year", state(r#"{"id":"abc","month":"-001-02"}"#)),
        ("plus_year", state(r#"{"id":"abc","month":"+001-02"}"#)),
        ("future_month", state(r#"{"id":"abc","month":"2026-02"}"#)),
        ("future_day", state(r#"{"id":"abc","month":"2026-01","day":20456}"#)),
        ("neg_tokens", state(r#"{"id":"abc","month":"2026-01","tokens":-0.5}"#)),
        ("big_count", state(r#"{"id":"abc","month":"2026-01","controlOver":4611686018427387905}"#)),
        ("dup_accounts", r#"{"v":2,"accounts":[{"id":"abc","month":"2026-01","used":3}],"accounts":[{"tokens":2}]}"#.into()),
        ("null_accounts", r#"{"v":2,"accounts":null}"#.into()),
        (
            "reuse_accounts",
            r#"{"v":2,"accounts":[{"id":"abc","month":"2026-01"},{"id":"abd","month":"2026-01","used":42}],"accounts":[{"id":"abc"}],"accounts":[{"used":1},{"tokens":5}]}"#.into(),
        ),
        (
            "reuse_cleared",
            r#"{"v":2,"accounts":[{"id":"abc","month":"2026-01"},{"id":"abd","month":"2026-01","used":42}],"accounts":[],"accounts":[{"id":"abc","month":"2026-01"},{"id":"abe","month":"2026-01"}]}"#.into(),
        ),
        ("v_float", r#"{"v":2.0,"accounts":[]}"#.into()),
    ];
    for (id, st) in restores {
        cases.push(steps(
            &format!("restore_{id}"),
            json!({"now": n, "meter": {"Cap": 1000, "ControlBurst": 100}}),
            vec![
                json!({"op": "restore", "state": st}),
                json!({"op": "write"}),
                json!({"op": "usage", "account": "abc"}),
            ],
        ));
    }
    cases.push(steps("quota", json!({"now": n, "quota": {"BytesPerSec": 100, "BurstBytes": 200, "FramesPerSec": 2,
        "SessionsPerSec": 1, "BurstSessions": 2}}), vec![
        json!({"op": "bind", "room": 1, "nodeId": node, "ent": null}),
        json!({"op": "frame", "room": 1, "n": 150}),
        json!({"op": "frame", "room": 1, "n": 100}),
        json!({"op": "frame", "room": 1, "n": 0}),
        json!({"op": "frame", "room": 1, "n": 0}),
        json!({"op": "session", "room": 1}),
        json!({"op": "session", "room": 1}),
        json!({"op": "session", "room": 1}),
        json!({"op": "qstats", "account": node}),
        json!({"op": "advance", "secs": 1}),
        json!({"op": "frame", "room": 1, "n": 100}),
        json!({"op": "bind", "room": 1, "nodeId": node, "ent": {"accountId": "q", "maxRateBytesPerSec": 50}}),
        json!({"op": "frame", "room": 1, "n": 100}),
        json!({"op": "frame", "room": 1, "n": 100}),
        json!({"op": "qstats", "account": "q"}),
        json!({"op": "bind", "room": 2, "nodeId": node2, "ent": {"accountId": "q", "tier": "free"}}),
        json!({"op": "qstats", "account": "acct:q"}),
        json!({"op": "drop", "room": 1}),
        json!({"op": "drop", "room": 2}),
        json!({"op": "prune"}),
        json!({"op": "advance", "secs": 10}),
        json!({"op": "prune"}),
    ]));
    cases.push(steps("quota_off_rate", json!({"now": n}), vec![
        json!({"op": "bind", "room": 1, "nodeId": node, "ent": {"accountId": "q", "tier": "pro"}}),
        json!({"op": "frame", "room": 1, "n": 16777216}),
        json!({"op": "frame", "room": 1, "n": 1}),
        json!({"op": "qstats", "account": "q"}),
        json!({"op": "bind", "room": 1, "nodeId": node, "ent": null}),
        json!({"op": "qstats", "account": "q"}),
    ]));
    cases.push(steps("traffic", json!({"now": n, "trafficNodes": [node], "lineBurst": 2, "lineRate": 1, "ent": {}, "meter": {"Cap": 10, "ControlBurst": 1}}), vec![
        json!({"op": "tsession", "nodeId": node, "to": 5, "from": 7, "answered": true, "admittedMs": n * 1000, "endedMs": n * 1000 + 1500, "by": "client", "code": 1000}),
        json!({"op": "tsession", "nodeId": node2, "to": 1, "from": 1, "answered": true, "endedMs": n * 1000}),
        json!({"op": "tsession", "nodeId": node, "to": 0, "from": 3, "answered": false, "endedMs": n * 1000}),
        json!({"op": "tsession", "nodeId": node, "to": 2, "from": 2, "answered": true, "admittedMs": n * 1000 + 10, "endedMs": n * 1000, "by": "node", "code": 4404}),
        json!({"op": "tsession", "nodeId": node, "to": 2, "from": 2, "answered": true, "endedMs": n * 1000, "by": "relay"}),
        json!({"op": "tover", "nodeId": node}),
        json!({"op": "count", "role": "node", "admitted": false}),
        json!({"op": "summarize", "live": [{"node": "abcdefgh", "listed": true, "to": 4, "from": 0}, {"node": "zz", "listed": false, "to": 0, "from": 0}]}),
        json!({"op": "advance", "secs": 3}),
        json!({"op": "summarize", "live": []}),
        json!({"op": "bind", "room": 1, "nodeId": node, "ent": null}),
        json!({"op": "charge", "room": 1, "sock": "c", "control": true, "n": 5, "toNode": true}),
        json!({"op": "charge", "room": 1, "sock": "c", "control": true, "n": 5, "toNode": true}),
        json!({"op": "tsession", "nodeId": node, "to": 1, "from": 1, "answered": true, "endedMs": (n + 3) * 1000}),
        json!({"op": "tstop"}),
    ]));
    cases.push(steps("traffic_quiet", json!({"now": n, "lineBurst": 1}), vec![
        json!({"op": "summarize", "live": []}),
        json!({"op": "tsession", "nodeId": node, "to": 1, "from": 1, "answered": true, "endedMs": n * 1000}),
        json!({"op": "tstop"}),
    ]));
}
