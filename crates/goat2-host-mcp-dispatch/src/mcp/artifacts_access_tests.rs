//! Who reaches an artifact another thread made (`goat-artifact://v1/<id>` links,
//! `docs/design/devlog/2026-12-24-cross-thread-artifact-links.md`): the owner's threads do, a thread
//! that may not read other conversations reaches only its own, and an outside client none.

use goat2_contracts::bot::BotSessionCapabilities as Caps;
use goat2_contracts::{
    ItemId, ModelSelection, ParentRef, RunId, RuntimeMode, ThreadId, ThreadKind,
};
use serde_json::{Value, json};

use super::handle_host;
use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::core::commands::{
    NewThread, create_thread_with_workspace_and_capabilities, engine_config,
};
use crate::mcp::extra_dispatch::test_support::make_host_with_artifacts;

fn thread(host: &Host, id: &str, ceiling: Option<Caps>) -> Caller {
    thread_under(host, id, ceiling, None)
}

fn thread_under(host: &Host, id: &str, ceiling: Option<Caps>, parent: Option<&Caller>) -> Caller {
    let model = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-5".into(),
        options: None,
    };
    create_thread_with_workspace_and_capabilities(
        host,
        Some(ThreadId::new(id)),
        NewThread {
            kind: if parent.is_some() {
                ThreadKind::Worker
            } else {
                ThreadKind::User
            },
            bot_id: None,
            parent: parent.map(|p| ParentRef::new(p.thread_id.clone(), ItemId::new("item_start"))),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            project_id: None,
            title: id.into(),
            engine: engine_config(
                &model,
                RuntimeMode::FullAccess,
                host.options().default_cwd.clone(),
            ),
        },
        None,
        ceiling,
    )
    .unwrap();
    Caller {
        thread_id: ThreadId::new(id),
        run_id: RunId::new(format!("run_{id}")),
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

async fn call(host: &Host, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
    handle_host(host, caller, path, args).await.unwrap()
}

async fn ok(host: &Host, caller: &Caller, path: &str, args: Value) -> Value {
    match call(host, caller, path, args).await {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{path}: {other:?}"),
    }
}

async fn refused(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> (ErrorCode, String, String) {
    match call(host, caller, path, args).await {
        SurfaceResult::Error { error } => (error.code, error.reason, error.message),
        other => panic!("{path} should be refused: {other:?}"),
    }
}

async fn create(host: &Host, caller: &Caller, title: &str) -> (String, Value) {
    let made = ok(
        host,
        caller,
        "artifact.create",
        json!({"title":title,"kind":"markdown","text":"private plan","clientRequestId":title.replace(|c: char| !c.is_ascii_alphanumeric(), "-")}),
    )
    .await;
    let id = made["artifact"]["artifactId"].as_str().unwrap().to_owned();
    (id, made)
}

fn denied() -> (ErrorCode, String, String) {
    (
        ErrorCode::PermissionDenied,
        "capability_denied".into(),
        "This thread can only use artifacts that it or a thread it started made.".into(),
    )
}

#[tokio::test]
async fn the_owners_other_threads_read_an_artifact_by_its_id() {
    let (host, _codex, _data) = make_host_with_artifacts().await;
    let maker = thread(&host, "thr_maker", None);
    let reader = thread(&host, "thr_reader", None);
    let (id, _) = create(&host, &maker, "Release plan").await;

    let read = ok(&host, &reader, "artifact.read", json!({"artifactId":id})).await;
    assert!(read["content"].as_str().unwrap().contains("private plan"));
    assert_eq!(read["provenance"]["trust"], "untrusted");
    let listed = ok(&host, &reader, "artifact.list", json!({})).await;
    assert_eq!(listed["artifacts"][0]["artifactId"], id);
    // Whoever names it next has the link that opens it, on this machine.
    let link = format!("[Release plan](goat-artifact://v1/{id}?host=local-dev)");
    assert_eq!(listed["artifacts"][0]["link"], link);
    assert_eq!(read["link"], link);

    let missing = format!("art_{}", "0".repeat(32));
    assert_eq!(
        refused(
            &host,
            &reader,
            "artifact.read",
            json!({"artifactId":missing})
        )
        .await
        .0,
        ErrorCode::NotFound
    );
    ok(
        &host,
        &maker,
        "artifact.delete",
        json!({"artifactId":id,"expectedVersion":1,"clientRequestId":"gone"}),
    )
    .await;
    assert_eq!(
        refused(&host, &reader, "artifact.read", json!({"artifactId":id}))
            .await
            .0,
        ErrorCode::NotFound
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_thread_without_history_reaches_only_its_own_artifacts() {
    let (host, _codex, _data) = make_host_with_artifacts().await;
    let owner = thread(&host, "thr_owner", None);
    let guest = thread(&host, "thr_guest", Some(Caps::NO_PERSONAL_CAPABILITIES));
    let (theirs, _) = create(&host, &owner, "Owner plan").await;
    let (own, _) = create(&host, &guest, "Guest note").await;

    for (path, args) in [
        ("artifact.read", json!({"artifactId":theirs})),
        (
            "artifact.update",
            json!({"artifactId":theirs,"expectedVersion":1,"text":"x","clientRequestId":"u"}),
        ),
        (
            "artifact.rename",
            json!({"artifactId":theirs,"title":"x","clientRequestId":"r"}),
        ),
        (
            "artifact.delete",
            json!({"artifactId":theirs,"expectedVersion":1,"clientRequestId":"d"}),
        ),
        ("artifact.list", json!({"threadId":"thr_owner"})),
    ] {
        assert_eq!(refused(&host, &guest, path, args).await, denied(), "{path}");
    }
    // A made-up id answers the same, words included and also for a write the store refuses for another
    // reason, so a refusal does not say which ids exist.
    let missing = format!("art_{}", "0".repeat(32));
    for (path, args) in [
        ("artifact.read", json!({"artifactId":missing})),
        (
            "artifact.rename",
            json!({"artifactId":missing,"title":"","clientRequestId":"r2"}),
        ),
        (
            "artifact.rename",
            json!({"artifactId":theirs,"title":"","clientRequestId":"r3"}),
        ),
        (
            "artifact.update",
            json!({"artifactId":missing,"expectedVersion":1,"text":"x".repeat(1024 * 1024 + 1),"clientRequestId":"u2"}),
        ),
        (
            "artifact.update",
            json!({"artifactId":missing,"expectedVersion":1,"path":"/etc/passwd","clientRequestId":"u2-path"}),
        ),
        (
            "artifact.update",
            json!({"artifactId":theirs,"expectedVersion":1,"path":"/etc/passwd","clientRequestId":"u3-path"}),
        ),
        (
            "artifact.delete",
            json!({"artifactId":missing,"expectedVersion":1,"clientRequestId":"m"}),
        ),
    ] {
        assert_eq!(refused(&host, &guest, path, args).await, denied(), "{path}");
    }
    let store = host.artifact_store().unwrap();
    let kept = store
        .read(&goat2_contracts::ArtifactId::new(&theirs), None)
        .unwrap();
    assert_eq!(
        (kept.text.as_str(), kept.artifact.title.as_str()),
        ("private plan", "Owner plan")
    );

    let listed = ok(&host, &guest, "artifact.list", json!({})).await;
    let ids: Vec<&str> = listed["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["artifactId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [own.as_str()]);
    ok(&host, &guest, "artifact.read", json!({"artifactId":own})).await;
    ok(
        &host,
        &guest,
        "artifact.update",
        json!({"artifactId":own,"expectedVersion":1,"text":"two","clientRequestId":"own"}),
    )
    .await;
    let gone = json!({"artifactId":own,"expectedVersion":2,"clientRequestId":"own-delete"});
    ok(&host, &guest, "artifact.delete", gone.clone()).await;
    // A retry after a lost answer still replays, though the artifact is gone.
    let replay = ok(&host, &guest, "artifact.delete", gone).await;
    assert_eq!(replay["replayed"], true);
    host.shutdown().await;
}

#[tokio::test]
async fn an_artifact_whose_thread_is_gone_stays_out_of_reach_without_history() {
    let (host, _codex, _data) = make_host_with_artifacts().await;
    let owner = thread(&host, "thr_deleted_maker", None);
    let guest = thread(&host, "thr_guest", Some(Caps::NO_PERSONAL_CAPABILITIES));
    let reader = thread(&host, "thr_reader", None);
    let (id, _) = create(&host, &owner, "Orphan").await;
    let store = host.artifact_store().unwrap();
    assert_eq!(store.detach_thread(&owner.thread_id).unwrap(), 1);
    let read = json!({"artifactId":id});
    assert_eq!(
        refused(&host, &guest, "artifact.read", read.clone()).await,
        denied()
    );
    ok(&host, &reader, "artifact.read", read).await;
    host.shutdown().await;
}

/// Nothing says whose thread it is, so it is not the owner's.
#[tokio::test]
async fn a_caller_whose_thread_this_host_does_not_know_reaches_no_other_artifact() {
    let (host, _codex, _data) = make_host_with_artifacts().await;
    let owner = thread(&host, "thr_owner", None);
    let (id, _) = create(&host, &owner, "Owner plan").await;
    let unknown = Caller {
        thread_id: ThreadId::new("thr_unknown"),
        ..owner
    };
    for (path, args) in [
        ("artifact.read", json!({"artifactId":id})),
        (
            "artifact.update",
            json!({"artifactId":id,"expectedVersion":1,"text":"x","clientRequestId":"u"}),
        ),
    ] {
        assert_eq!(
            refused(&host, &unknown, path, args).await,
            denied(),
            "{path}"
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn a_write_answers_a_link_that_opens_from_any_thread_and_machine() {
    let (host, _codex, _data) = make_host_with_artifacts().await;
    let maker = thread(&host, "thr_maker", None);
    let guest = thread(&host, "thr_guest", Some(Caps::NO_PERSONAL_CAPABILITIES));
    // A title cannot end the label early or start another link.
    let (id, made) = create(&host, &maker, "a](https://evil.test) [b").await;
    assert_eq!(
        made["link"],
        format!("[a (https evil.test) b](goat-artifact://v1/{id}?host=local-dev)")
    );
    // A thread kept from the owner's other conversations is not told the machine's id.
    let (id, made) = create(&host, &guest, "Guest note").await;
    assert_eq!(
        made["link"],
        format!("[Guest note](goat-artifact://v1/{id})")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_thread_without_history_reaches_what_its_own_worker_made() {
    let (host, _codex, _data) = make_host_with_artifacts().await;
    let guest = thread(&host, "thr_guest", Some(Caps::NO_PERSONAL_CAPABILITIES));
    let worker = thread_under(&host, "thr_worker", None, Some(&guest));
    let (made, _) = create(&host, &worker, "Worker report").await;
    let (parents, _) = create(&host, &guest, "Guest plan").await;
    ok(
        &host,
        &guest,
        "artifact.update",
        json!({"artifactId":made,"expectedVersion":1,"text":"two","clientRequestId":"edit"}),
    )
    .await;
    let listed = ok(
        &host,
        &guest,
        "artifact.list",
        json!({"threadId":"thr_worker"}),
    )
    .await;
    assert_eq!(listed["artifacts"][0]["artifactId"], made);
    // Not the other way round, as thread.read answers a worker about its parent.
    assert_eq!(
        refused(
            &host,
            &worker,
            "artifact.read",
            json!({"artifactId":parents})
        )
        .await,
        denied()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn library_arguments_never_widen_what_a_thread_may_list() {
    let (host, _codex, _data) = make_host_with_artifacts().await;
    let owner = thread(&host, "thr_owner", None);
    let guest = thread(&host, "thr_guest", Some(Caps::NO_PERSONAL_CAPABILITIES));
    create(&host, &owner, "Owner plan").await;
    let (own, _) = create(&host, &guest, "Guest plan").await;
    for args in [
        json!({"query":"plan"}),
        json!({"view":"all"}),
        json!({"purpose":"plan","sort":"title"}),
    ] {
        let listed = ok(&host, &guest, "artifact.list", args.clone()).await;
        let found = listed["artifacts"].as_array().unwrap();
        assert_eq!(found.len(), 1, "{args}: {listed}");
        assert_eq!(found[0]["artifactId"], own);
        let all = ok(&host, &owner, "artifact.list", args).await;
        assert_eq!(all["artifacts"].as_array().unwrap().len(), 2, "{all}");
    }
    let named = json!({"threadId":"thr_owner","query":"plan"});
    assert_eq!(
        refused(&host, &guest, "artifact.list", named).await,
        denied()
    );
    host.shutdown().await;
}
