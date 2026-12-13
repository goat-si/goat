//! B5 #31 (P15-6): a person's sidebar keeps the thread groups feed (`subscribe_thread_groups`) while the Live
//! Orchestration Board is closed, and the members of a group across three machines report progress for 60 s. The feed
//! sends its snapshot and nothing for member progress (only a change to a group sends again), so what the sidebar
//! receives stays within 3,000 B however busy the group is. The board, when it opens, reads that feed and the cards the
//! client already holds: it subscribes to nothing of its own.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    CommandError, CommandValue, OrchestrationRequest, ThreadGroupCreateInput, ThreadGroupListInput,
    ThreadGroupMemberInput, ThreadGroupRoleKnown, ThreadGroupUpdateInput, ThreadId,
};
use goat2_host_ports::api::{OrchestrationUi, thread_groups_not_served};
use goat2_host_store::ThreadStore;
use goat2_host_store::thread_groups::ThreadGroupStore;
use serde_json::json;

use crate::data;
use crate::gate::{self, Row};
use crate::host::{self, BudgetHost, Frame, bytes, send, texts, until, wire_bytes};

/// The feed side of the host: its store; the person's changes are not part of this scenario.
struct StoreOnly(Arc<ThreadGroupStore>);

#[async_trait]
impl OrchestrationUi for StoreOnly {
    fn thread_group_store(&self) -> Result<Arc<ThreadGroupStore>, String> {
        Ok(self.0.clone())
    }
    async fn person_orchestration(
        &self,
        _client_request_id: &str,
        _request: OrchestrationRequest,
    ) -> Result<CommandValue, CommandError> {
        Err(thread_groups_not_served())
    }
}

const OWNER: &str = "node-home";
const NOW: &str = "2026-12-13T00:00:00Z";

pub async fn rows(rows: &mut Vec<Row>) {
    let (dir, store) = host::store();
    let groups = ThreadGroupStore::open(dir.path())
        .map(Arc::new)
        .expect("groups store");
    let host = Arc::new(BudgetHost::new(store));
    // The lead and a worker run here; two workers run on Studio and on Build Box (their progress reaches this host
    // over Pen 2 as cards, never through the group).
    let lead = ThreadId::from("thr_group_lead");
    let worker = ThreadId::from("thr_group_worker");
    for (id, title) in [
        (&lead, "Ship thread groups across the fleet"),
        (&worker, "Store and spawn rollback"),
    ] {
        host.store
            .create(id, data::created(title, None))
            .expect("create");
    }
    let member = |machine: &str, thread: &str, role| ThreadGroupMemberInput {
        machine_id: Some(machine.to_owned()),
        thread_id: ThreadId::from(thread),
        role: Some(role),
    };
    let group = groups
        .create(
            OWNER,
            lead.as_str(),
            ThreadGroupCreateInput {
                title: Some("Thread groups rollout".into()),
                members: vec![
                    member(OWNER, lead.as_str(), ThreadGroupRoleKnown::Parent),
                    member(OWNER, worker.as_str(), ThreadGroupRoleKnown::Child),
                    member(
                        "node-studio",
                        "thr_group_board",
                        ThreadGroupRoleKnown::Child,
                    ),
                    member("node-buildbox", "thr_group_ci", ThreadGroupRoleKnown::Child),
                ],
                ..ThreadGroupCreateInput::default()
            },
            true,
            NOW,
            None,
        )
        .expect("create group");

    let mut options = host::options();
    options.orchestration = Some(Arc::new(StoreOnly(groups.clone())));
    let (url, server) = host::serve(host.clone(), options).await;
    let mut ws = host::connect_zstd(&url).await;
    let up = send(
        &mut ws,
        json!({"type": "subscribe_thread_groups", "subId": "groups"}),
    )
    .await;
    let snapshot = until(&mut ws, |v| v["type"] == "thread_groups").await;

    // 60 s of progress: each local member reports every 5 s (12 card versions each), as #23's children do.
    for step in 0..12 {
        for thread in [&lead, &worker] {
            let run = "run_0001";
            let events = if step == 0 {
                vec![
                    data::input(1, "Work through your part."),
                    data::run_started(run, "in_0001"),
                ]
            } else {
                vec![data::item(
                    thread.as_str(),
                    run,
                    &format!("{run}_p{step:02}"),
                    json!({"type": "assistant_message", "messageId": format!("{run}_p{step:02}"), "streaming": false, "text": format!("Step {step} of 12 done.")}),
                )]
            };
            host.append_and_publish(thread, events);
        }
    }
    // A change to the group is the next thing the feed sends; whatever came before it came during the progress.
    let mut rename = ThreadGroupUpdateInput::new(group.group_id.clone());
    rename.title = Some("Thread groups rollout (done)".into());
    groups.update(rename, NOW, None).expect("rename");
    let mut after = until(&mut ws, |v| v["type"] == "thread_groups").await;
    let sentinel = after.pop().expect("the change's frame");
    let measured: Vec<Frame> = snapshot.iter().chain(after.iter()).cloned().collect();

    let listed =
        serde_json::to_value(groups.list(&ThreadGroupListInput::default())).expect("groups");
    let sent = |frame: &Frame| frame.value["groups"].clone();
    let integrity = match (snapshot.as_slice(), after.is_empty()) {
        ([first], true) if sent(&sentinel) == listed && sent(first)[0]["members"] == listed[0]["members"] => {
            Ok("the snapshot carries the group's four members on three machines; 0 frames for 24 member progress cards".to_owned())
        }
        (_, false) => Err(format!("{} frame(s) during member progress", after.len())),
        _ => Err("the feed's groups do not match the store".to_owned()),
    };
    rows.push(Row {
        id: 31,
        name: "thread-groups-progress-60s-panel-closed",
        bucket: "B5",
        ring: "B",
        wire: wire_bytes(&measured) + up,
        decoded: bytes(&measured) + up,
        frames: measured.len(),
        projected: gate::projected_ws(&texts(&measured)) + up,
        integrity,
        path: "the sidebar's thread groups feed while a 4-member group on 3 machines reports progress for 60 s, board closed",
    });
    server.abort();
}
