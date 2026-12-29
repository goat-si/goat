//! The tool list Aside keeps for its whole account. It reads it outside every conversation.

use std::collections::BTreeMap;

use goat2_host::auth::ClientTokenMode;
use goat2_host::device::DeviceConfigureInput;
use serde_json::{Value, json};

use super::rig::{Rig, report};

const ALL: [&str; 4] = ["goat_describe", "goat_call", "goat_screen_run", "goat_run"];
const OUTSIDE: [&str; 2] = ["goat_describe", "goat_call"];

fn names(tools: &[Value]) -> Vec<&str> {
    tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect()
}

fn with_argument(tools: &[Value]) -> usize {
    let argument = |tool: &&Value| tool["inputSchema"]["properties"]["goatTurn"].is_object();
    tools.iter().filter(argument).count()
}

#[tokio::test]
async fn asides_tool_list_does_not_depend_on_a_running_turn() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let session = rig.connect(&token, "aside-browser").await.expect("an id");
    let idle = rig.tools(&token, Some(&session)).await;
    assert_eq!(names(&idle), ALL);
    assert_eq!(with_argument(&idle), 4);
    for tool in &idle {
        let argument = &tool["inputSchema"]["properties"]["goatTurn"];
        assert_eq!(argument["type"], "string");
        let required = tool["inputSchema"]["required"].as_array();
        assert!(required.is_none_or(|names| !names.contains(&json!("goatTurn"))));
    }
    let one = rig.start("aside", "one").await;
    assert_eq!(rig.tools(&token, Some(&session)).await, idle, "one runs");
    let _two = rig.start("aside", "two").await;
    assert_eq!(rig.tools(&token, Some(&session)).await, idle, "two run");
    rig.finish(&one).await;
    assert_eq!(rig.tools(&token, Some(&session)).await, idle, "one ended");
    // Showing the cells lets nobody run them.
    rig.is_outside(&token, "listed, but no turn named").await;
}

#[tokio::test]
async fn only_aside_with_a_full_token_and_the_setting_gets_the_longer_list() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    let aside = rig.connect(&token, "aside-browser").await.expect("an id");
    // Default-on: an enabled Aside account gets the longer list before the key is ever saved.
    assert_eq!(names(&rig.tools(&token, Some(&aside)).await), ALL);
    // Turning it off shrinks the list back to outside-client tools only.
    rig.share(Some("false")).await;
    let off = rig.tools(&token, Some(&aside)).await;
    assert_eq!(names(&off), OUTSIDE);
    assert_eq!(with_argument(&off), 0);
    // Turning it back on restores the longer list.
    rig.share(Some("true")).await;
    assert_eq!(names(&rig.tools(&token, Some(&aside)).await), ALL);
    assert_eq!(rig.connect(&token, "claude-ai").await, None);
    let (weaker, _) = rig.token(ClientTokenMode::Auto, None);
    let _turn = rig.start("aside", "running").await;
    for (token, session) in [
        (&token, None),
        (&token, Some("other")),
        (&weaker, Some(&*aside)),
    ] {
        let tools = rig.tools(token, session).await;
        assert_eq!(names(&tools), OUTSIDE, "{session:?}");
        assert_eq!(with_argument(&tools), 0);
    }
}

#[tokio::test]
async fn cells_that_are_off_are_not_listed() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let session = rig.connect(&token, "aside-browser").await.expect("an id");
    rig.set_account("aside", "codeMode", Some("off")).await;
    let off = rig.tools(&token, Some(&session)).await;
    assert_eq!(names(&off), ALL[..3]);
    rig.set_account("aside", "codeMode", None).await;
    assert_eq!(names(&rig.tools(&token, Some(&session)).await), ALL);

    rig.update_settings(|all| all.disabled_built_in_skills = vec!["code-mode".into()]);
    assert_eq!(names(&rig.tools(&token, Some(&session)).await), ALL[..3]);
    rig.update_settings(|all| {
        all.computer_use_enabled = false;
        all.enable_agent_browser_access = false;
    });
    let devices = DeviceConfigureInput {
        agent_access_enabled: Some(false),
        ..DeviceConfigureInput::default()
    };
    rig.host.devices().configure(devices).await.unwrap();
    assert_eq!(names(&rig.tools(&token, Some(&session)).await), OUTSIDE);
}

/// Aside goes on with the list it saved before the update until the person refreshes it.
#[tokio::test]
async fn a_list_without_the_argument_leaves_aside_an_outside_client() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let mut workers = BTreeMap::new();
    for key in ["old-1", "old-2", "old-3"] {
        workers.insert(key, rig.worker(key).await);
    }
    assert_eq!(with_argument(&rig.tools(&token, None).await), 0);
    rig.is_outside(&token, "an old list").await;
    let read = rig.call(&token, "thread.list", json!({})).await;
    assert_eq!(read["status"], "ok", "{read}");
    for worker in workers.values() {
        assert_eq!(rig.reported(worker), None);
    }
    // The same connection, once the list has the argument.
    let worker = &workers["old-2"];
    let ok = rig
        .call_in(
            &token,
            &rig.goat_turn(worker),
            "thread.report_result",
            report("new"),
        )
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(rig.reported(worker).as_deref(), Some("new"));
}

/// The MCP client of the installed Aside against this host: it reads the list on a connection of its own, and then each
/// conversation calls over another. Runs no Aside turn and changes nothing in Aside.
/// Run it with `cargo test -p goat2-host --test mcp_aside_thread_bridge -- --ignored installed_aside`.
#[tokio::test]
#[ignore = "needs an installed Aside on macOS and node"]
async fn the_client_of_the_installed_aside_sends_the_id_back() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let workers = [rig.worker("one").await, rig.worker("two").await];
    // The third conversation is one the person has outside GOAT.
    let turns = json!([rig.goat_turn(&workers[0]), rig.goat_turn(&workers[1]), null]);
    let input = json!({ "url": rig.url, "token": token, "turns": turns });
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/mcp_aside_thread_bridge/aside_client.cjs"
    );
    let ran = tokio::process::Command::new("node")
        .arg(script)
        .env("GOAT_TEST_ASIDE_CLIENT", input.to_string())
        .output()
        .await
        .unwrap();
    let errors = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{errors}");
    let told: Value = serde_json::from_slice(&ran.stdout).unwrap();
    assert_eq!(told["failures"], json!({}));
    let tools = told["tools"].as_array().unwrap();
    assert_eq!(names(tools), ALL);
    assert_eq!(with_argument(tools), 4);
    for (n, worker) in workers.iter().enumerate() {
        assert_eq!(rig.reported(worker), Some(format!("conversation {n}")));
        assert_eq!(told["answers"][n].as_array().unwrap().len(), 1, "no note");
    }
    let outside = told["answers"][2].as_array().unwrap();
    let refused = outside[0].as_str().unwrap();
    assert!(refused.contains("thread_credential_required"), "{refused}");
    assert!(outside[1].as_str().unwrap().contains("named no goatTurn"));
}
