use serde_json::{Value, json};

use super::workflow_model::WorkflowAgentState as State;
use super::workflow_progress::{AgentKey, WorkflowProgress};

fn agent(index: u64, state: &str, more: Value) -> Value {
    let mut entry = json!({
        "type": "workflow_agent", "index": index, "label": format!("alpha:{index}"),
        "state": state, "phaseIndex": 1, "phaseTitle": "Alpha",
    });
    let fields = entry.as_object_mut().unwrap();
    fields.extend(more.as_object().cloned().unwrap_or_default());
    entry
}

fn apply(progress: &mut WorkflowProgress, entries: Vec<Value>) {
    progress.apply_frame(&json!({"workflow_progress": entries}));
}

fn state(progress: &WorkflowProgress, index: u64) -> State {
    progress.agents[&AgentKey::Index(index)].state
}

#[test]
fn a_started_member_without_a_start_time_is_queued() {
    let mut progress = WorkflowProgress::default();
    apply(
        &mut progress,
        vec![agent(1, "start", json!({"queuedAt": 1000}))],
    );
    assert_eq!(state(&progress, 1), State::Queued);
    apply(
        &mut progress,
        vec![agent(1, "start", json!({"startedAt": 2000}))],
    );
    assert_eq!(state(&progress, 1), State::Running);
    apply(&mut progress, vec![agent(2, "something-new", json!({}))]);
    assert_eq!(
        state(&progress, 2),
        State::Running,
        "an unknown state never settles"
    );
}

#[test]
fn metrics_and_previews_are_read_and_kept_through_sparse_frames() {
    let mut progress = WorkflowProgress::default();
    let full = json!({
        "startedAt": 5, "agentId": "a1", "model": "claude-opus-5", "attempt": 2, "tokens": 71_141,
        "toolCalls": 3, "durationMs": 1277, "lastToolName": "Read", "lastToolSummary": "src/lib.rs",
        "promptPreview": "Reply with exactly: A1", "cached": true,
    });
    apply(&mut progress, vec![agent(1, "start", full)]);
    let summary = progress.agents[&AgentKey::Index(1)].summary();
    assert_eq!(
        summary.as_deref(),
        Some("Read: src/lib.rs · 3 tool calls · 71141 tokens · cached")
    );
    apply(
        &mut progress,
        vec![agent(1, "done", json!({"resultPreview": "A1"}))],
    );
    let done = &progress.agents[&AgentKey::Index(1)];
    assert_eq!(done.state, State::Completed);
    assert_eq!(done.agent_id.as_deref(), Some("a1"));
    assert_eq!(done.model.as_deref(), Some("claude-opus-5"));
    assert_eq!(
        (done.tokens, done.tool_calls, done.duration_ms),
        (Some(71_141), Some(3), Some(1277))
    );
    assert_eq!(done.last_tool_name.as_deref(), Some("Read"));
    assert_eq!(done.last_tool_summary.as_deref(), Some("src/lib.rs"));
    assert_eq!(
        done.prompt_preview.as_deref(),
        Some("Reply with exactly: A1")
    );
    assert!(done.cached);
    assert_eq!(done.summary().as_deref(), Some("A1"));
}

#[test]
fn an_older_attempt_is_ignored_and_a_newer_one_starts_clean() {
    let mut progress = WorkflowProgress::default();
    apply(
        &mut progress,
        vec![agent(
            1,
            "error",
            json!({"attempt": 1, "tokens": 100, "resultPreview": "old"}),
        )],
    );
    apply(
        &mut progress,
        vec![
            json!({"type": "workflow_agent", "index": 1, "label": "alpha:1", "state": "start",
            "attempt": 2, "startedAt": 3000}),
        ],
    );
    let retried = &progress.agents[&AgentKey::Index(1)];
    assert_eq!(retried.state, State::Running);
    assert_eq!((retried.tokens, &retried.result_preview), (None, &None));
    assert_eq!(
        retried.phase_title.as_deref(),
        Some("Alpha"),
        "it keeps its phase"
    );
    apply(
        &mut progress,
        vec![agent(
            1,
            "done",
            json!({"attempt": 2, "resultPreview": "new"}),
        )],
    );
    apply(
        &mut progress,
        vec![agent(
            1,
            "error",
            json!({"attempt": 1, "resultPreview": "late"}),
        )],
    );
    let settled = &progress.agents[&AgentKey::Index(1)];
    assert_eq!(settled.state, State::Completed);
    assert_eq!(settled.result_preview.as_deref(), Some("new"));
}

#[test]
fn a_state_never_goes_backwards_within_an_attempt() {
    for (reached, late, kept) in [
        ("done", "start", State::Completed),
        ("done", "queued", State::Completed),
        ("done", "error", State::Completed),
        ("error", "start", State::Failed),
        ("error", "done", State::Failed),
        ("start", "queued", State::Running),
    ] {
        let mut progress = WorkflowProgress::default();
        let at = json!({"attempt": 2, "startedAt": 1010});
        apply(&mut progress, vec![agent(1, reached, at.clone())]);
        apply(&mut progress, vec![agent(1, late, at)]);
        assert_eq!(state(&progress, 1), kept, "{reached} then {late}");
    }
}

#[test]
fn a_user_stop_is_told_apart_from_a_failure() {
    let mut progress = WorkflowProgress::default();
    let running = json!({"startedAt": 1});
    apply(
        &mut progress,
        vec![
            agent(1, "error", json!({"startedAt": 1})),
            agent(2, "start", running.clone()),
            agent(3, "start", running.clone()),
        ],
    );
    progress.note_user_stop();
    // Claude reports every member again as it ends the run: the first failed on its own, the
    // second was cut off by the stop, the third failed while the stop was on its way.
    apply(
        &mut progress,
        vec![
            agent(1, "error", json!({"endedWithRun": "stopped"})),
            agent(2, "error", json!({"endedWithRun": "stopped"})),
            agent(3, "error", json!({})),
        ],
    );
    assert_eq!(state(&progress, 1), State::Failed);
    assert_eq!(state(&progress, 2), State::Stopped);
    assert_eq!(state(&progress, 3), State::Failed);

    // A CLI that does not mark them: after the stop, only the snapshot vouches for a failure.
    let mut unmarked = WorkflowProgress::default();
    apply(
        &mut unmarked,
        vec![
            agent(1, "error", json!({})),
            agent(2, "start", running.clone()),
        ],
    );
    unmarked.note_user_stop();
    apply(
        &mut unmarked,
        vec![agent(1, "error", json!({})), agent(2, "error", json!({}))],
    );
    assert_eq!(state(&unmarked, 1), State::Failed);
    assert_eq!(state(&unmarked, 2), State::Stopped);

    // A refused stop leaves later failures as failures.
    let mut refused = WorkflowProgress::default();
    apply(&mut refused, vec![agent(1, "start", running)]);
    refused.note_user_stop();
    refused.forget_user_stop();
    apply(&mut refused, vec![agent(1, "error", json!({}))]);
    assert_eq!(state(&refused, 1), State::Failed);
}

#[test]
fn phases_count_every_member_before_the_list_is_capped() {
    let mut progress = WorkflowProgress::default();
    let mut entries = vec![
        json!({"type": "workflow_phase", "index": 1, "title": "Alpha"}),
        json!({"type": "workflow_phase", "index": 2, "title": "Beta"}),
    ];
    for index in 0..300 {
        let mut entry = match index % 3 {
            0 => agent(index, "done", json!({})),
            1 => agent(index, "start", json!({"startedAt": 1})),
            _ => agent(index, "queued", json!({})),
        };
        if index == 299 {
            entry = agent(
                index,
                "error",
                json!({"phaseIndex": 2, "phaseTitle": "Beta"}),
            );
        }
        entries.push(entry);
    }
    apply(&mut progress, entries);
    let phases = progress.phase_counts();
    assert_eq!(phases.len(), 2);
    assert_eq!(
        (
            phases[0].completed,
            phases[0].running,
            phases[0].queued,
            phases[0].failed
        ),
        (100, 100, 99, 0)
    );
    assert_eq!(
        (phases[1].title.as_deref(), phases[1].failed),
        (Some("Beta"), 1)
    );
    let listed = progress.listed_agents(150);
    assert_eq!(listed.len(), 150);
    assert_eq!(listed[0].state, State::Failed, "failed first");
    assert!(listed[1..101].iter().all(|a| a.state == State::Running));
    assert!(listed[101..].iter().all(|a| a.state == State::Queued));
    assert_eq!(
        progress.summary().as_deref(),
        Some("Alpha 101/300 · 1 failed · 100 running · 99 queued")
    );
}

#[test]
fn an_agent_with_its_own_task_joins_its_place_in_the_script() {
    let mut progress = WorkflowProgress::default();
    let started = json!({"description": "alpha:one", "prompt": "Do it", "parent_task_id": "w1"});
    progress.apply_agent_task("a1", "task_started", &started);
    progress.apply_agent_task(
        "a1",
        "task_progress",
        &json!({"last_tool_name": "Bash", "summary": "Running tests",
            "usage": {"total_tokens": 9, "tool_uses": 2, "duration_ms": 30}}),
    );
    assert_eq!(progress.agents.len(), 1);
    apply(
        &mut progress,
        vec![agent(1, "start", json!({"agentId": "a1", "startedAt": 1}))],
    );
    assert_eq!(progress.agents.len(), 1, "one member, not two");
    let joined = &progress.agents[&AgentKey::Index(1)];
    assert_eq!(joined.prompt_preview.as_deref(), Some("Do it"));
    assert_eq!((joined.tokens, joined.tool_calls), (Some(9), Some(2)));
    progress.apply_agent_task(
        "a1",
        "task_notification",
        &json!({"status": "completed", "summary": "All green"}),
    );
    let ended = &progress.agents[&AgentKey::Index(1)];
    assert_eq!(ended.state, State::Completed);
    assert_eq!(ended.result_preview.as_deref(), Some("All green"));
}

#[test]
fn totals_and_the_usage_limit_wait_follow_the_frames() {
    let mut progress = WorkflowProgress::default();
    let usage = |tokens: u64| json!({"total_tokens": tokens, "tool_uses": 1, "duration_ms": 5});
    progress.apply_frame(&json!({"usage": usage(250), "usage_limit_wait": {"resetsAt": 1}}));
    progress.apply_frame(&json!({"usage": usage(100), "usage_limit_wait": true}));
    assert_eq!(
        progress.tokens,
        Some(250),
        "a late frame takes nothing back"
    );
    assert!(progress.usage_limit_wait);
    assert_eq!(
        progress.summary().as_deref(),
        Some("waiting for the usage limit")
    );
    progress.apply_frame(&json!({"last_tool_name": "Grep"}));
    assert!(!progress.usage_limit_wait);
    assert_eq!(progress.summary().as_deref(), Some("Grep"));
}

#[test]
fn the_output_file_corrects_what_the_end_had_to_assume() {
    let mut progress = WorkflowProgress::default();
    apply(
        &mut progress,
        vec![
            agent(
                1,
                "start",
                json!({"startedAt": 1, "promptPreview": "One", "agentId": "a1"}),
            ),
            agent(2, "start", json!({"startedAt": 1})),
        ],
    );
    progress.settle(State::Completed, State::Stopped);
    let full = progress.rehydrated(&[agent(1, "error", json!({"resultPreview": "boom"}))]);
    assert_eq!(state(&full, 1), State::Failed);
    let first = &full.agents[&AgentKey::Index(1)];
    assert_eq!(
        first.prompt_preview.as_deref(),
        Some("One"),
        "live frames fill the gaps"
    );
    assert_eq!(state(&full, 2), State::Completed);
}
