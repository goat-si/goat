//! Work that wakes a bot later (a wait, a background command, a pull request watch) goes on where the run that set it up
//! stood.

use goat2_contracts::{ClientFrame, ThreadId};
use goat2_host::api::{Caller, McpHost, SurfaceResult, WsHost};
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::json;

use super::prs;
use super::world::{World, eventually, ok, outcome};

/// The bot of `caller` waits for a file. When it appears, the host wakes the bot.
pub async fn wait_for_file(w: &World, caller: &Caller, path: &std::path::Path) {
    let waiting = (w.host.mcp())
        .bot_wait_until(
            caller,
            goat2_host::api::BotWaitUntilArgs {
                condition: goat2_host::api::WaitCondition::FileExists {
                    path: path.display().to_string(),
                },
                ttl_seconds: None,
                label: Some("the price list".into()),
                client_request_id: None,
            },
        )
        .await;
    ok(&waiting);
}

/// A person asked for work that has to wait. When the wait ends, the bot may still ask another bot.
#[tokio::test]
async fn a_wait_a_person_asked_for_may_hand_work_on() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let list = w.folder().join("prices.txt");
    w.person(&a, "tell Scout when the list is there").await;
    wait_for_file(&w, &w.caller(&a).await, &list).await;
    w.finish(&a, "I will tell Scout.").await;
    std::fs::write(&list, "42").unwrap();
    w.read(&a, "(file_exists) ended").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "the list is there").await);
    w.host.shutdown().await;
}

/// A wait keeps the count of the run that started it, so waiting is no way back to the first hop.
#[tokio::test]
async fn a_wait_goes_on_with_the_count_of_its_run() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    let list = w.folder().join("prices.txt");
    w.person(&a, "compare the prices").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "hop one").await);
    w.read(&b, "hop one").await;
    wait_for_file(&w, &w.caller(&b).await, &list).await;
    w.finish(&b, "I will look when it is there.").await;
    std::fs::write(&list, "42").unwrap();
    w.read(&b, "(file_exists) ended").await;
    let cb = w.caller(&b).await;
    ok(&w.send(&cb, &c, "hop two").await);
    w.read(&c, "hop two").await;
    let cc = w.caller(&c).await;
    ok(&w.send(&cc, &b, "hop three").await);
    w.read(&b, "hop three").await;
    ok(&w.send(&cb, &c, "hop four").await);
    w.read(&c, "hop four").await;
    assert_eq!(outcome(&w.send(&cc, &b, "hop five").await), "hop_limit");
    w.host.shutdown().await;
}

/// Everything one message of a person leads to shares one exchange, so a bot that keeps setting up waits gets no fresh
/// budget.
#[tokio::test]
async fn waits_of_one_request_share_one_exchange() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    let (first, second) = (w.folder().join("first"), w.folder().join("second"));
    w.person(&a, "watch both lists").await;
    wait_for_file(&w, &w.caller(&a).await, &first).await;
    w.finish(&a, "I am watching.").await;
    std::fs::write(&first, "1").unwrap();
    w.read(&a, "(file_exists) ended").await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &b, "the first is there").await);
    wait_for_file(&w, &ca, &second).await;
    w.finish(&a, "One is there.").await;
    std::fs::write(&second, "2").unwrap();
    eventually("the second wake", || {
        w.inputs(&a, "(file_exists) ended").len() == 2
    })
    .await;
    let ca = w.caller(&a).await;
    ok(&w.send(&ca, &c, "the second is there").await);
    let flows = w.flows();
    assert_eq!(flows.len(), 1, "{flows:?}");
    assert_eq!(flows[0].hops.len(), 2, "{flows:?}");
    w.host.shutdown().await;
}

/// Lets the host look at the pull request until `bot` was told about `text`.
async fn told_about(w: &World, bot: &ThreadId, text: &str) {
    let start = std::time::Instant::now();
    while w.inputs(bot, text).is_empty() {
        assert!(start.elapsed().as_secs() < 20, "never told about: {text}");
        w.host.sweep_pr_watch().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
    w.read(bot, text).await;
}

#[tokio::test]
async fn a_background_command_goes_on_with_the_count_of_its_run() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "compare the prices").await;
    ok(&w.send(&w.caller(&a).await, &b, "hop one").await);
    w.read(&b, "hop one").await;
    let command = json!({"command": "sleep 1; echo compared", "clientRequestId": "compare"});
    w.tool(&w.caller(&b).await, "process.run", command).await;
    w.finish(&b, "I am comparing them.").await;
    w.read(&b, "compared").await;
    ok(&w.send(&w.caller(&b).await, &c, "please check").await);
    let flows = w.flows();
    assert_eq!(flows.len(), 1, "{flows:?}");
    assert_eq!(flows[0].hops.last().unwrap().hop, 2, "{flows:?}");
    w.host.shutdown().await;
}

/// Every comment wakes the bot, and all these wakes share the exchange of the message that asked for the watch.
#[tokio::test]
async fn updates_of_a_watched_pull_request_share_one_exchange() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "look after the pull request").await;
    let watch = json!({"url": prs::URL});
    w.tool(&w.caller(&a).await, "pull_request.watch", watch)
        .await;
    w.finish(&a, "I am watching it.").await;
    let w = w.restart().await;
    w.prs.comment("Rename the flag.");
    told_about(&w, &a, "Rename the flag.").await;
    ok(&w.send(&w.caller(&a).await, &b, "rename the flag").await);
    w.finish(&a, "Scout renames it.").await;
    w.prs.comment("Add a test.");
    told_about(&w, &a, "Add a test.").await;
    ok(&w.send(&w.caller(&a).await, &c, "add a test").await);
    let flows = w.flows();
    assert_eq!(flows.len(), 1, "{flows:?}");
    assert_eq!(flows[0].hops.len(), 2, "{flows:?}");
    w.host.shutdown().await;
}

/// A person can switch a watch on without a run.
#[tokio::test]
async fn a_watch_a_person_switched_on_may_hand_work_on() {
    let w = World::new().await;
    let (a, b, _) = w.bots();
    let watch = json!({
        "type": "watch_thread_pull_request", "reqId": "watch", "clientRequestId": "watch", "threadId": a,
        "pullRequest": {"host": "github.com", "repository": "acme/repo", "number": 7}, "watching": true, "url": prs::URL
    });
    let watch: ClientFrame = serde_json::from_value(watch).unwrap();
    w.host.command(watch).await.unwrap();
    w.prs.comment("Rename the flag.");
    told_about(&w, &a, "Rename the flag.").await;
    ok(&w.send(&w.caller(&a).await, &b, "rename the flag").await);
    w.host.shutdown().await;
}

/// A bot starts a thread of its own and is woken when that has ended. It may then ask another bot, and the count goes on.
#[tokio::test]
async fn the_end_of_a_launched_thread_goes_on_with_the_count_of_its_launcher() {
    let w = World::new().await;
    let (a, b, c) = w.bots();
    w.person(&a, "ask the other bot").await;
    ok(&w.send(&w.caller(&a).await, &b, "build it").await);
    w.read(&b, "build it").await;
    let launch = json!({"title": "The build", "message": "build the app", "scratch": true});
    let launch = serde_json::from_value(launch).unwrap();
    let launched = w
        .host
        .mcp()
        .thread_launch(&w.caller(&b).await, launch)
        .await;
    let SurfaceResult::Ok {
        value: launched, ..
    } = launched
    else {
        panic!("{launched:?}")
    };
    let lane = ThreadId::new(launched["threadId"].as_str().unwrap());
    w.finish(&b, "The build runs.").await;
    w.read(&lane, "build the app").await;
    w.finish(&lane, "The build is done.").await;
    w.read(&b, "The build is done.").await;
    ok(&w.send(&w.caller(&b).await, &c, "check the build").await);
    let hop = (w.flows().iter().flat_map(|f| f.hops.clone()))
        .find(|h| h.to_thread == c)
        .map(|h| h.hop);
    assert_eq!(hop, Some(2));
    w.host.shutdown().await;
}
