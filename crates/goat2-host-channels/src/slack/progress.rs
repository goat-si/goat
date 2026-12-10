//! One live progress message per Slack conversation. When a run of the conversation's bot lasts
//! longer than [PROGRESS_AFTER], the host posts one short message in the conversation, edits that
//! same message when the phase changes (waiting for an answer, working again), and deletes it when
//! the run ends, whether it finished, was stopped or failed, so the thread keeps only real replies.
//!
//! [ProgressBook] holds the state and the pure decisions; [follow_run] and [set_phase] make the
//! helper calls. Every Slack call is best effort: a failure leaves at most one stale message,
//! never a second one.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};

use crate::slack::tools::SlackToolIo;
use crate::slack_agent::{AgentState, GOAT_ICON, Target};

/// A run shorter than this never shows a progress message.
pub const PROGRESS_AFTER: Duration = Duration::from_secs(8);
const CALL_TIMEOUT: Duration = Duration::from_secs(20);

/// What the progress message says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProgressPhase {
    #[default]
    Working,
    /// The run waits for a person (an approval or a question card above).
    WaitingForYou,
}

impl ProgressPhase {
    pub fn text(self) -> &'static str {
        match self {
            Self::Working => ":hourglass_flowing_sand: Still working on it…",
            Self::WaitingForYou => ":raised_hand: Waiting for your answer above…",
        }
    }
}

/// The progress message posted in Slack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedProgress {
    pub channel_id: String,
    pub ts: String,
    pub shown: ProgressPhase,
}

#[derive(Debug, Default)]
struct Entry {
    generation: u64,
    busy: bool,
    phase: ProgressPhase,
    posting: bool,
    posted: Option<PostedProgress>,
}

/// What to do once a post answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AfterPost {
    Keep,
    /// The run ended (or a newer one started) while the post was in flight.
    Delete(PostedProgress),
    /// The phase changed while the post was in flight.
    Update(PostedProgress),
}

/// Progress state of every conversation thread, keyed by GOAT thread id.
#[derive(Debug, Default)]
pub struct ProgressBook {
    threads: HashMap<String, Entry>,
    /// Generations count up across every thread and never repeat, so a late answer to a run
    /// whose entry was dropped is never taken for a later run's post.
    last_generation: u64,
}

impl ProgressBook {
    /// A run started. Some(generation) arms the timer; None: a run is already being followed.
    pub fn busy(&mut self, thread_id: &str) -> Option<u64> {
        let next = self.last_generation + 1;
        let entry = self.threads.entry(thread_id.to_owned()).or_default();
        if entry.busy {
            return None;
        }
        self.last_generation = next;
        entry.generation = next;
        entry.busy = true;
        entry.phase = ProgressPhase::Working;
        Some(entry.generation)
    }

    /// The timer of `generation` fired: Some(phase) to post now (at most one post per run).
    pub fn due(&mut self, thread_id: &str, generation: u64) -> Option<ProgressPhase> {
        let entry = self.threads.get_mut(thread_id)?;
        if entry.generation != generation || !entry.busy || entry.posting || entry.posted.is_some()
        {
            return None;
        }
        entry.posting = true;
        Some(entry.phase)
    }

    /// The post of `generation` failed or could not be made: nothing is shown.
    pub fn post_failed(&mut self, thread_id: &str, generation: u64) {
        if let Some(entry) = self.threads.get_mut(thread_id)
            && entry.generation == generation
        {
            entry.posting = false;
        }
    }

    /// The post of `generation` landed as `posted`.
    pub fn posted(
        &mut self,
        thread_id: &str,
        generation: u64,
        posted: PostedProgress,
    ) -> AfterPost {
        let Some(entry) = self.threads.get_mut(thread_id) else {
            return AfterPost::Delete(posted);
        };
        if entry.generation != generation || !entry.busy {
            return AfterPost::Delete(posted);
        }
        entry.posting = false;
        let phase = entry.phase;
        let changed = posted.shown != phase;
        let shown = PostedProgress {
            shown: phase,
            ..posted
        };
        entry.posted = Some(shown.clone());
        if changed {
            AfterPost::Update(shown)
        } else {
            AfterPost::Keep
        }
    }

    /// The phase of the running run changed: Some(message) to edit in place.
    pub fn phase(&mut self, thread_id: &str, phase: ProgressPhase) -> Option<PostedProgress> {
        let entry = self.threads.get_mut(thread_id)?;
        if !entry.busy || entry.phase == phase {
            return None;
        }
        entry.phase = phase;
        let posted = entry.posted.as_mut()?;
        posted.shown = phase;
        Some(posted.clone())
    }

    /// The run ended (finished, stopped or failed): Some(message) to delete.
    pub fn idle(&mut self, thread_id: &str) -> Option<PostedProgress> {
        self.last_generation += 1;
        let next = self.last_generation;
        let entry = self.threads.get_mut(thread_id)?;
        entry.generation = next;
        entry.busy = false;
        entry.posting = false;
        let posted = entry.posted.take();
        if posted.is_none() {
            self.threads.remove(thread_id);
        }
        posted
    }
}

fn base(target: &Target, lease_seq: u64) -> Value {
    json!({"connectionId": target.connection_id, "leaseSeq": lease_seq, "channelId": target.channel_id})
}

async fn delete(io: &dyn SlackToolIo, target: &Target, lease_seq: u64, posted: &PostedProgress) {
    let mut params = base(target, lease_seq);
    params["channelId"] = json!(posted.channel_id);
    params["ts"] = json!(posted.ts);
    if let Err(err) = io
        .request("slack/delete_message", params, CALL_TIMEOUT)
        .await
    {
        tracing::debug!(%err, "Slack progress delete failed (best effort)");
    }
}

async fn update(io: &dyn SlackToolIo, target: &Target, lease_seq: u64, posted: &PostedProgress) {
    let mut params = base(target, lease_seq);
    params["channelId"] = json!(posted.channel_id);
    params["ts"] = json!(posted.ts);
    params["text"] = json!(posted.shown.text());
    if let Err(err) = io
        .request("slack/update_message", params, CALL_TIMEOUT)
        .await
    {
        tracing::debug!(%err, "Slack progress update failed (best effort)");
    }
}

fn target_of(agent: &AgentState, thread_id: &str) -> Option<(Target, Option<String>, bool)> {
    let inner = agent.lock();
    let state = inner.threads.get(thread_id)?;
    let target = state.target.clone()?;
    let no_customize = inner.no_customize.contains(&target.connection_id);
    Some((target, state.bot_name.clone(), no_customize))
}

/// Follows one run edge of `thread_id`: `busy` waits `after` and posts the message if the run
/// still goes on; idle deletes the message. `lease` answers the running lease of a connection.
pub async fn follow_run(
    io: &dyn SlackToolIo,
    agent: &AgentState,
    thread_id: &str,
    busy: bool,
    after: Duration,
    lease: impl Fn(&str) -> Option<u64>,
) {
    if !busy {
        let posted = agent.lock().progress.idle(thread_id);
        if let Some(posted) = posted
            && let Some((target, _, _)) = target_of(agent, thread_id)
            && let Some(lease_seq) = lease(&target.connection_id)
        {
            delete(io, &target, lease_seq, &posted).await;
        }
        return;
    }
    let Some(generation) = agent.lock().progress.busy(thread_id) else {
        return;
    };
    tokio::time::sleep(after).await;
    let Some(phase) = agent.lock().progress.due(thread_id, generation) else {
        return;
    };
    let found = target_of(agent, thread_id)
        .and_then(|(t, bot, nc)| lease(&t.connection_id).map(|seq| (t, bot, nc, seq)));
    let Some((target, bot_name, no_customize, lease_seq)) = found else {
        agent.lock().progress.post_failed(thread_id, generation);
        return;
    };
    let mut params = base(&target, lease_seq);
    let mut text = phase.text().to_owned();
    match (bot_name, no_customize) {
        (Some(name), false) => {
            params["username"] = json!(name);
            params["iconUrl"] = json!(GOAT_ICON);
        }
        (Some(name), true) => text = format!("{name}: {text}"),
        (None, _) => {}
    }
    params["text"] = json!(text);
    if let Some(ts) = target.thread_ts() {
        params["threadTs"] = json!(ts);
    }
    let ts = match io.request("slack/tool_post", params, CALL_TIMEOUT).await {
        Ok(answer) => answer["ts"].as_str().map(str::to_owned),
        Err(err) => {
            tracing::debug!(%err, "Slack progress post failed (best effort)");
            None
        }
    };
    let Some(ts) = ts else {
        agent.lock().progress.post_failed(thread_id, generation);
        return;
    };
    let posted = PostedProgress {
        channel_id: target.channel_id.clone(),
        ts,
        shown: phase,
    };
    let next = agent.lock().progress.posted(thread_id, generation, posted);
    match next {
        AfterPost::Keep => {}
        AfterPost::Delete(posted) => delete(io, &target, lease_seq, &posted).await,
        AfterPost::Update(posted) => update(io, &target, lease_seq, &posted).await,
    }
}

/// A change the progress message follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressEdge {
    /// A run of the conversation's bot started (`true`) or ended.
    Run(bool),
    /// The run waits for a person (`true`: an open request card) or works again.
    Waiting(bool),
}

/// Follows one [ProgressEdge] of `thread_id` ([follow_run], [set_phase]).
pub async fn follow(
    io: &dyn SlackToolIo,
    agent: &AgentState,
    thread_id: &str,
    edge: ProgressEdge,
    lease: impl Fn(&str) -> Option<u64>,
) {
    match edge {
        ProgressEdge::Run(busy) => {
            follow_run(io, agent, thread_id, busy, PROGRESS_AFTER, lease).await
        }
        ProgressEdge::Waiting(waiting) => {
            let phase = if waiting {
                ProgressPhase::WaitingForYou
            } else {
                ProgressPhase::Working
            };
            set_phase(io, agent, thread_id, phase, lease).await;
        }
    }
}

/// The running run of `thread_id` changed phase: the posted message (if any) is edited in place.
pub async fn set_phase(
    io: &dyn SlackToolIo,
    agent: &AgentState,
    thread_id: &str,
    phase: ProgressPhase,
    lease: impl Fn(&str) -> Option<u64>,
) {
    let changed = agent.lock().progress.phase(thread_id, phase);
    if let Some(posted) = changed
        && let Some((target, _, _)) = target_of(agent, thread_id)
        && let Some(lease_seq) = lease(&target.connection_id)
    {
        update(io, &target, lease_seq, &posted).await;
    }
}
