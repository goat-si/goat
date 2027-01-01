use std::collections::VecDeque;
use std::sync::Mutex;

use goat2_contracts::goat_app::GoatAppCaller::LocalAgent;

use super::super::manage::tests::*;
use super::*;

/// The servers of apps. Each request is kept with the address and the secret it had.
#[derive(Default)]
pub(in crate::apps) struct Servers {
    asked: Mutex<Vec<String>>,
    answers: Mutex<VecDeque<Value>>,
}

#[async_trait]
impl RemoteMcp for Servers {
    async fn request(
        &self,
        server: &RemoteServer,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RemoteError> {
        let (url, bearer) = (&server.url, server.bearer.as_str());
        let asked = format!("{method} {} {url} {bearer}", params["name"]);
        self.asked.lock().unwrap().push(asked);
        let answer = self.answers.lock().unwrap().pop_front();
        answer.ok_or(RemoteError::Unreachable)
    }
}

/// The secret goes to the server it was bound for, while the owner lets the app connect and the Vault is open. The rows
/// a server sends go to the windows and not to the agent.
#[tokio::test]
async fn an_app_calls_its_server_with_the_secret_bound_for_it() {
    let r = rig(&[]);
    r.bridge().await;
    const SEND: &str = "app.bridge.send";
    let send = || r.call(LocalAgent, SEND);
    assert_eq!(send().await, Err("app_not_connected".into()));
    let connect = |url: &str| json!({"remoteMcp": {"url": url, "auth": "bearer_secret"}, "network": {"allowlist": []}});
    let here = connect("https://a.example.com/mcp");
    r.set("set_bridge", here).await.unwrap();
    assert_eq!(send().await, Err("app_tool_unavailable".into()));

    let rows = json!([{"id": "1", "title": "Ann", "badgeCount": 2}]);
    let sent = json!({"content": [], "_meta": {"goat/sidebarItems": rows}});
    let bad = json!({"_meta": {"goat/sidebarItems": [{"id": "", "title": "x"}]}});
    let schema = json!({"type": "object", "required": ["text"]});
    let send_tool = json!({"name": "send", "description": "Send it", "inputSchema": schema});
    let listed = json!({"tools": [{"name": "wipe"}, send_tool]});
    (r.servers.answers.lock().unwrap()).extend([sent, bad, listed, json!([])]);
    assert_eq!(send().await, Ok(json!({"content": [], "_meta": {}})));
    let shown = async || {
        let app = r.rpc("get", json!({"appId": "bridge"})).await.unwrap();
        app["app"]["sidebarItems"].clone()
    };
    assert_eq!(shown().await, rows);
    assert_eq!(send().await, Ok(json!({"_meta": {}})));
    assert_eq!(shown().await, rows, "a list that breaks a rule is dropped");
    let said = r.seen(LocalAgent, SEND).await[0]["tools"][0].clone();
    assert_eq!(
        (&said["inputSchema"], &said["description"]),
        (&schema, &json!("Send it"))
    );
    let odd = r.seen(LocalAgent, SEND).await[0]["tools"][0]["note"].clone();
    assert_eq!(odd, "The app's server does not offer this now.");
    let asked = std::mem::take(&mut *r.servers.asked.lock().unwrap());
    let to = format!("https://a.example.com/mcp {BEARER}");
    let call = format!("tools/call \"send\" {to}");
    let list = format!("tools/list null {to}");
    assert_eq!(
        asked,
        [call.clone(), call.clone(), call, list.clone(), list]
    );

    // The button of a window, which shows whether the tool did it.
    let failed = json!({"content": [], "isError": true});
    let answers = [json!({"content": []}), failed];
    r.servers.answers.lock().unwrap().extend(answers);
    for ok in [true, false] {
        let press = json!({"appId": "bridge", "tool": "send", "args": {}});
        assert_eq!(r.rpc("call_tool", press).await.unwrap()["ok"], ok);
    }
    let undeclared = json!({"appId": "bridge", "tool": "wipe"});
    let undeclared = r.rpc("call_tool", undeclared).await;
    assert_eq!(undeclared, Err("app_not_available".into()));
    assert_eq!(
        std::mem::take(&mut *r.servers.asked.lock().unwrap()).len(),
        2
    );

    let late = r.hub.dispatch(LATE, None, SEND, json!({})).await;
    let late = late.unwrap_err();
    assert_eq!(
        (late.reason.as_str(), late.retryable),
        ("app_changed", true)
    );
    r.fence(true);
    assert_eq!(send().await, Err("vault_fenced".into()));
    let bind = json!({"slot": "token", "vaultKeyRef": "TOKEN"});
    let bound = r.set("bind_secret", bind).await;
    assert_eq!(bound, Err("vault_fenced".into()));
    r.fence(false);
    let elsewhere = connect("https://b.example.com/mcp");
    r.set("set_bridge", elsewhere).await.unwrap();
    assert_eq!(send().await, Err("secret_not_bound".into()));
    assert!(r.servers.asked.lock().unwrap().is_empty());
}
