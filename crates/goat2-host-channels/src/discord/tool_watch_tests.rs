use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;

use super::super::tests::{Bridge, configure, manager};
use super::*;
use crate::discord::SecretToken;

/// Discord as a table of answers by path. An unknown path is not found.
struct Discord {
    answers: HashMap<String, Value>,
    refused: Option<(&'static str, u16)>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl DiscordToolApi for Discord {
    async fn request(
        &self,
        _: &SecretToken,
        method: &str,
        path: &str,
        _: Option<Value>,
    ) -> Result<Value, DiscordRestError> {
        assert_eq!(method, "GET", "watching only reads");
        self.asked.lock().unwrap().push(path.to_owned());
        let failed = |status| {
            Err(DiscordRestError::Http {
                status,
                message: "no".into(),
            })
        };
        if let Some((prefix, status)) = self.refused
            && path.contains(prefix)
        {
            return failed(status);
        }
        self.answers.get(path).cloned().map_or(failed(404), Ok)
    }
    async fn send(
        &self,
        _: &SecretToken,
        _: &DiscordSendMessageRequest,
        _: &[String],
    ) -> SendOutcome {
        panic!("watching never sends");
    }
}

const VIEW: &str = "1024";

fn channel(id: &str, name: &str, kind: u64, overwrites: Value) -> Value {
    json!({
        "id": id, "guild_id": "11", "name": name, "type": kind,
        "permission_overwrites": overwrites
    })
}

fn deny() -> Value {
    json!([{ "id": "11", "type": 0, "allow": "0", "deny": VIEW }])
}

/// A server where everyone may view channels, unless a channel says otherwise.
fn server() -> Discord {
    let channels = vec![
        channel("20", "releases", 0, json!([])),
        channel("21", "founders", 0, deny()),
        channel("22", "news", 5, json!([])),
        channel("23", "ideas", 15, json!([])),
        channel("24", "lounge", 2, json!([])),
    ];
    let mut thread = channel("30", "rollout", 11, Value::Null);
    thread["parent_id"] = json!("20");
    let mut hidden = channel("31", "offer", 11, Value::Null);
    hidden["parent_id"] = json!("21");
    let mut private_thread = channel("32", "secret", 12, Value::Null);
    private_thread["parent_id"] = json!("20");
    let mut answers: HashMap<String, Value> = channels
        .iter()
        .chain([&thread, &hidden, &private_thread])
        .map(|c| {
            (
                format!("/channels/{}", c["id"].as_str().unwrap()),
                c.clone(),
            )
        })
        .collect();
    answers.insert("/channels/40".into(), json!({ "id": "40", "type": 1 }));
    answers.insert(
        "/channels/50".into(),
        json!({ "id": "50", "type": 0, "guild_id": "99" }),
    );
    answers.insert("/guilds/11/channels".into(), json!(channels));
    answers.insert(
        "/guilds/11".into(),
        json!({ "id": "11", "roles": [{ "id": "11", "permissions": VIEW }] }),
    );
    Discord {
        answers,
        refused: None,
        asked: Mutex::default(),
    }
}

#[test]
fn discord_visibility_follows_the_everyone_role() {
    let role = |bits: &str| json!([{ "id": "11", "permissions": bits }]);
    let with = |overwrites: Value| json!({ "permission_overwrites": overwrites });
    let overwrite =
        |allow: &str, deny: &str| with(json!([{ "id": "11", "allow": allow, "deny": deny }]));
    let views = |roles: &Value, channel: &Value| everyone_views("11", roles, channel);
    assert!(views(&role(VIEW), &with(json!([]))));
    assert!(!views(&role(VIEW), &overwrite("0", VIEW)));
    // A server that hides everything opens single channels.
    assert!(!views(&role("0"), &with(json!([]))));
    assert!(views(&role("0"), &overwrite(VIEW, "0")));
    assert!(views(&role("8"), &overwrite("0", VIEW)), "administrator");
    // An overwrite for some role does not open a channel to everyone.
    let team = with(json!([{ "id": "77", "allow": VIEW, "deny": "0" }]));
    assert!(!views(&role("0"), &team));
    for (roles, channel) in [
        (Value::Null, with(json!([]))),
        (json!([]), with(json!([]))),
        (role("many"), with(json!([]))),
        (role(VIEW), json!({})),
        (role(VIEW), with(json!([{ "id": "11" }]))),
    ] {
        assert!(!views(&roles, &channel), "{roles} {channel}");
    }
}

#[tokio::test]
async fn discord_find_knows_kind_visibility_and_scope() {
    let (m, _dir) = manager(&["a"], false);
    let runtime = DiscordToolRuntime::new(&m, None);
    let api = server();
    for (id, expected) in [
        ("20", Ok(("releases", true))),
        ("21", Ok(("founders", false))),
        ("22", Ok(("news", true))),
        ("30", Ok(("rollout", true))),
        ("31", Ok(("offer", false))),
        ("32", Ok(("secret", false))),
        ("23", Err(WatchError::NoMessages)),
        ("24", Err(WatchError::NoMessages)),
        ("50", Err(WatchError::NotFound)),
        ("60", Err(WatchError::NotFound)),
        ("releases", Err(WatchError::NotFound)),
    ] {
        let found = runtime.find_with(Some(&api), "a", id).await;
        let expected = expected.map(|(name, public)| WatchChannel {
            id: id.into(),
            name: name.into(),
            public,
        });
        assert_eq!(found, expected, "{id}");
    }
    assert!(runtime.find_with(Some(&api), "a", "40").await.is_err());
    // Without the roles nothing is known to be public.
    let mut blind = server();
    blind.answers.remove("/guilds/11");
    let found = runtime.find_with(Some(&blind), "a", "20").await.unwrap();
    assert!(!found.public);

    let (m, _dir) = manager(&["a"], true);
    let listed = DiscordToolRuntime::new(&m, None);
    assert!(listed.find_with(Some(&api), "a", "20").await.is_ok());
    assert_eq!(
        listed.find_with(Some(&api), "a", "22").await,
        Err(WatchError::NotFound),
        "outside the connection's channel list"
    );
}

#[tokio::test]
async fn discord_public_list_leaves_out_private_channels_and_other_kinds() {
    let (m, _dir) = manager(&["a"], false);
    let api = server();
    let names =
        |found: Vec<WatchChannel>| -> Vec<String> { found.into_iter().map(|c| c.name).collect() };
    let runtime = DiscordToolRuntime::new(&m, None);
    let found = runtime.public_with(Some(&api), "a").await.unwrap();
    assert_eq!(names(found), ["releases", "news"]);
    let (m, _dir) = manager(&["a"], true);
    let listed = DiscordToolRuntime::new(&m, None);
    let found = listed.public_with(Some(&api), "a").await.unwrap();
    assert_eq!(names(found), ["releases"]);
}

#[tokio::test]
async fn discord_messages_come_oldest_first_and_a_check_tells_blank_from_refused() {
    let (m, _dir) = manager(&["a"], false);
    let runtime = DiscordToolRuntime::new(&m, None);
    let mut api = server();
    let message = |id: &str, text: &str, bot: bool| {
        json!({
            "id": id, "channel_id": "20", "content": text, "timestamp": "2026-12-23T01:00:00Z",
            "author": { "id": "9", "username": "ann", "global_name": "Ann", "bot": bot }
        })
    };
    api.answers.insert(
        "/channels/20/messages?limit=50&after=100".into(),
        json!([
            message("1000", "second", false),
            message("999", "first", true)
        ]),
    );
    let read = runtime
        .messages_with(Some(&api), "a", "20", Some("100"), 50)
        .await
        .unwrap();
    let seen: Vec<_> = read
        .iter()
        .map(|m| (m.id.as_str(), m.content.as_str(), m.author_is_bot))
        .collect();
    assert_eq!(seen, [("999", "first", true), ("1000", "second", false)]);
    assert_eq!(read[0].author_username, "Ann");

    let check = "/channels/20/messages?limit=5";
    for (page, expected) in [
        (json!([]), ReadCheck::Confirmed),
        (json!([message("1", "hi", false)]), ReadCheck::Confirmed),
        (json!([message("1", "", false)]), ReadCheck::NoText),
        (json!([message("1", "", true)]), ReadCheck::Confirmed),
    ] {
        api.answers.insert(check.into(), page.clone());
        let checked = runtime.check_with(Some(&api), "a", "20").await;
        assert_eq!(checked, Ok(expected), "{page}");
    }
    api.refused = Some(("/messages", 403));
    assert!(matches!(
        runtime.check_with(Some(&api), "a", "20").await,
        Err(WatchError::Unreadable(_))
    ));
    api.refused = Some(("/messages", 500));
    assert_eq!(
        runtime.check_with(Some(&api), "a", "20").await,
        Ok(ReadCheck::Unconfirmed)
    );
}

#[tokio::test]
async fn discord_bridge_says_what_is_public_and_an_older_one_makes_everything_private() {
    let (m, _dir) = manager(&["a"], false);
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    let info = json!({ "id": "20", "name": "releases", "type": 0, "guild_id": "11" });
    let list = json!([{ "id": "20", "name": "releases", "type": 0 }]);
    let bridge = Bridge::new(vec![info.clone(), list.clone(), json!({ "ids": ["20"] })]);
    let runtime = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
    assert!(runtime.watch_find("a", "20").await.unwrap().public);
    let old = Bridge::new(vec![info, list, json!({ "error": "unknown operation" })]);
    let runtime = DiscordToolRuntime::new(&m, None).with_managed(&old);
    assert!(!runtime.watch_find("a", "20").await.unwrap().public);
}
