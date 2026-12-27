//! Search tests that need the facade's `ws` frame code (`hit_wire`, `take_frame`, `reply`), split
//! out of `search/tests.rs` when the rest moved to goat2-host-search (PART_HOT Wave 1c). The helpers
//! (`created`, `input`, `run_started`, `answer`, `run_finished`, `World`) are copies of the ones there.

use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, FollowUpMode, InputAccepted, InputId, InputMode, InputSource, ItemCompleted,
    ItemId, LogEvent, ModelSelection, ProjectId, RunFinished, RunId, RunOutcome, RunStarted,
    RuntimeMode, ThreadCreated, ThreadId, ThreadKind,
};

use super::{SearchIndex, SearchRequest, SearchingStore};
use crate::store::{LaneAStore, ThreadStore};

fn created(title: &str, project: Option<&str>) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
        project_id: project.map(ProjectId::new),
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

fn input(id: &str, text: &str) -> LogEvent {
    LogEvent::InputAccepted(InputAccepted {
        context_records: Vec::new(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: InputId::from(id),
        from: InputSource::User,
        kind: None,
        source: None,
        request_hash: None,
        mode: InputMode::Followup,
        text: text.into(),
        attachments: Vec::new(),
        client_request_id: format!("c-{id}"),
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    })
}

fn run_started(run: &str, inputs: &[&str]) -> LogEvent {
    LogEvent::RunStarted(RunStarted {
        run_id: RunId::from(run),
        input_ids: inputs.iter().map(|i| InputId::from(*i)).collect(),
        generation: 1,
        engine_ref: None,
    })
}

fn answer(thread: &ThreadId, run: &str, text: &str) -> LogEvent {
    let mut item = crate::engine::fake::assistant_item(
        thread,
        &ItemId::from(format!("i-{run}").as_str()),
        "t",
        text,
    );
    item.run_id = Some(RunId::from(run));
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: RunId::from(run),
        item,
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

fn run_finished(run: &str) -> LogEvent {
    LogEvent::RunFinished(RunFinished {
        run_id: RunId::from(run),
        outcome: RunOutcome::Completed,
        reason: None,
        token_usage: None,
        stopped_by: None,
        model_unavailable: None,
    })
}

/// A thread store over a temp folder, wrapped for search, reopenable.
struct World {
    dir: tempfile::TempDir,
    store: Option<Arc<SearchingStore>>,
    runs: usize,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut world = Self {
            dir,
            store: None,
            runs: 0,
        };
        // A new host on an empty data dir: its start-up catch-up marks the new index complete.
        let index = world.open();
        index.catch_up(&**world.store().inner()).unwrap();
        assert!(index.is_complete());
        world
    }

    /// Closes the store once its writes are indexed (a host that went quiet before it stopped:
    /// dropping the store stops the indexer without finishing queued writes).
    fn close(&mut self) {
        if let Some(store) = self.store.take() {
            assert!(
                store
                    .index()
                    .wait_indexed(std::time::Duration::from_secs(10))
            );
        }
    }

    fn open(&mut self) -> Arc<SearchIndex> {
        self.close();
        let (lane, _) = LaneAStore::open(self.dir.path()).unwrap();
        let index = SearchIndex::open(self.dir.path()).unwrap();
        self.store = Some(Arc::new(SearchingStore::new(Arc::new(lane), index.clone())));
        index
    }

    fn store(&self) -> &Arc<SearchingStore> {
        self.store.as_ref().unwrap()
    }

    fn index(&self) -> &Arc<SearchIndex> {
        self.store().index()
    }

    fn thread(&self, id: &str, title: &str, project: Option<&str>) -> ThreadId {
        let id = ThreadId::from(id);
        self.store().create(&id, created(title, project)).unwrap();
        id
    }

    /// A person's message that ran, and the answer.
    fn say(&mut self, thread: &ThreadId, user: &str, reply: Option<&str>) {
        self.runs += 1;
        let run = format!("r{}", self.runs);
        let inp = format!("in{}", self.runs);
        let mut events = vec![input(&inp, user), run_started(&run, &[&inp])];
        if let Some(reply) = reply {
            events.push(answer(thread, &run, reply));
        }
        events.push(run_finished(&run));
        self.store().append(thread, events).unwrap();
    }

    fn search(&self, req: SearchRequest) -> Vec<super::SearchMatch> {
        self.index().search(&req).unwrap().matches
    }
}

#[test]
fn search_index_and_wire_preserve_kind_and_side_chat() {
    let world = World::new();
    for (id, kind, side) in [
        ("user", ThreadKind::User, false),
        ("bot", ThreadKind::Bot, false),
        ("worker", ThreadKind::Worker, false),
        ("side", ThreadKind::User, true),
    ] {
        let mut card = created("Obsidian metadata", None);
        card.kind = kind.clone();
        card.side_chat_of = side.then(|| ThreadId::from("parent"));
        world.store().create(&ThreadId::from(id), card).unwrap();
        let hit = world
            .search(SearchRequest {
                query: "Obsidian".into(),
                limit: 50,
                ..SearchRequest::default()
            })
            .into_iter()
            .find(|m| m.thread_id.as_str() == id)
            .unwrap();
        assert_eq!(hit.kind, Some(kind.clone()));
        assert_eq!(hit.side_chat, side.then_some(true));
        let wire = super::ws::hit_wire(hit);
        assert_eq!(wire.kind, Some(kind));
        assert_eq!(wire.side_chat, side.then_some(true));
    }
}

#[test]
fn kind_and_side_chat_filters_apply_before_hit_limit_and_ws_clamps_host_name() {
    let world = World::new();
    let mut eligible = created("Obsidian older user", None);
    eligible.kind = ThreadKind::User;
    world
        .store()
        .create(&ThreadId::from("user-older"), eligible)
        .unwrap();
    for i in 0..25 {
        let mut hidden = created(&format!("Obsidian hidden {i}"), None);
        match i % 3 {
            0 => hidden.kind = ThreadKind::Bot,
            1 => hidden.kind = ThreadKind::Worker,
            _ => {
                hidden.kind = ThreadKind::User;
                hidden.side_chat_of = Some(ThreadId::from("user-older"));
            }
        }
        world
            .store()
            .create(&ThreadId::from(format!("hidden-{i}")), hidden)
            .unwrap();
    }
    let unfiltered = world
        .index()
        .search(&SearchRequest {
            query: "Obsidian".into(),
            titles_only: true,
            limit: 20,
            ..SearchRequest::default()
        })
        .unwrap();
    assert_eq!(unfiltered.matches.len(), 20);
    assert!(
        !unfiltered
            .matches
            .iter()
            .any(|m| m.thread_id.as_str() == "user-older"),
        "without host-side filtering, 25 newer bot/worker/side-chat rows crowd out the user thread"
    );

    let filtered = world
        .index()
        .search(&SearchRequest {
            query: "Obsidian".into(),
            titles_only: true,
            kinds: Some(vec![ThreadKind::User]),
            exclude_side_chats: true,
            limit: 20,
            ..SearchRequest::default()
        })
        .unwrap();
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.matches.len(), 1);
    assert_eq!(filtered.matches[0].thread_id.as_str(), "user-older");

    let mut hit = filtered.matches[0].clone();
    hit.host_name = Some(format!("  {}  ", "M".repeat(250)));
    let wire = super::ws::hit_wire(hit.clone());
    assert_eq!(wire.host_name.as_deref().map(str::len), Some(200));
    hit.host_name = Some("   ".into());
    assert_eq!(super::ws::hit_wire(hit).host_name, None);
}

fn search_frame(w: &World, frame: serde_json::Value) -> serde_json::Value {
    let frame: goat2_contracts::ClientFrame = serde_json::from_value(frame).unwrap();
    let Ok(taken) = super::ws::take_frame(frame) else {
        panic!("not a search_threads frame");
    };
    let reply = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(super::ws::reply(
            Some(w.index().clone()),
            taken.req_id,
            taken.request,
        ));
    serde_json::to_value(reply).unwrap()
}

#[test]
fn search_threads_frame_scopes_projects_titles_only_pages_and_names_the_answers_run() {
    let mut w = World::new();
    let a = w.thread("a", "plover notes", Some("p1"));
    w.say(
        &a,
        "where does it nest",
        Some("the plover nests on the shore"),
    );
    let b = w.thread("b", "other", Some("p2"));
    w.say(&b, "a plover again", None);
    let c = w.thread("c", "unrelated", Some("p3"));
    w.say(&c, "a plover in p3", None);
    // Two projects of three; newest first; an answer hit names its run.
    let reply = search_frame(
        &w,
        serde_json::json!({"type":"search_threads","reqId":"r","clientRequestId":"k",
            "query":"plover","projectIds":["p1","p2"]}),
    );
    let found = &reply["value"]["searchThreads"];
    let ids: Vec<&str> = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["b", "a"], "{reply}");
    let hit_a = &found["matches"][1];
    assert_eq!(hit_a["source"], "assistant", "{reply}");
    assert_eq!(hit_a["projectId"], "p1", "{reply}");
    assert_eq!(hit_a["runId"], "r1", "{reply}");
    assert!(
        hit_a["messageId"].is_string() && hit_a["messageCreatedAt"].is_string(),
        "{reply}"
    );
    assert!(
        found["matches"][0].get("runId").is_none(),
        "a person's message has no run: {reply}"
    );
    // Titles only: the message hits are left out.
    let reply = search_frame(
        &w,
        serde_json::json!({"type":"search_threads","reqId":"r","clientRequestId":"k",
            "query":"plover","titlesOnly":true}),
    );
    let found = &reply["value"]["searchThreads"];
    assert_eq!(found["total"], 1, "{reply}");
    assert_eq!(found["matches"][0]["threadId"], "a", "{reply}");
    assert_eq!(found["matches"][0]["source"], "title", "{reply}");
    // Paging over all three.
    let reply = search_frame(
        &w,
        serde_json::json!({"type":"search_threads","reqId":"r","clientRequestId":"k",
            "query":"plover","limit":2}),
    );
    let found = &reply["value"]["searchThreads"];
    assert_eq!(
        (
            found["total"].as_u64(),
            found["hasMore"].as_bool(),
            found["nextOffset"].as_u64()
        ),
        (Some(3), Some(true), Some(2)),
        "{reply}"
    );
    let reply = search_frame(
        &w,
        serde_json::json!({"type":"search_threads","reqId":"r","clientRequestId":"k",
            "query":"plover","limit":2,"offset":2}),
    );
    let found = &reply["value"]["searchThreads"];
    assert_eq!(found["matches"][0]["threadId"], "a", "{reply}");
    assert_eq!(found["hasMore"], false, "{reply}");
    // An empty projectIds list matches nothing.
    let reply = search_frame(
        &w,
        serde_json::json!({"type":"search_threads","reqId":"r","clientRequestId":"k",
            "query":"plover","projectIds":[]}),
    );
    assert_eq!(reply["value"]["searchThreads"]["total"], 0, "{reply}");
}
