//! The transport authenticates a principal. Only a reviewed message can enter
//! the normal UI command path. Live itself never owns an engine or tool grant.
mod context;
mod dispatch;
mod notices;
mod reads;
mod receipts;
mod scope;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::WsHost;
use crate::core::Host;
use goat2_contracts::{
    ClientFrame, ExpectedPoolOwner, InputMode, LiveV2Action as Action, LiveV2Activity as Activity,
    LiveV2Approval, LiveV2Code as Code, LiveV2Features, LiveV2Id as Id, LiveV2Input as Input,
    LiveV2Link, LiveV2LinkKind, LiveV2Observation, LiveV2Scope as Kind, LiveV2Text,
    LiveV2Work as Work, LiveV2WorkState as State, ThreadCard, ThreadId, ThreadKind,
};
use goat2_host_mesh::caller_authority::{self, CallerAuthority};
use goat2_host_speech::live_action::*;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

fn fresh() -> LiveResult<Id> {
    Id::new(Uuid::new_v4().to_string()).ok_or(Code::Limit)
}
fn input(s: &str) -> LiveResult<Input> {
    Input::new(s).ok_or(Code::InvalidFrame)
}
fn short(s: &str) -> Option<LiveV2Text> {
    LiveV2Text::new(
        goat2_secret_redaction::redact_text(s)
            .lines()
            .take(5)
            .collect::<Vec<_>>()
            .join("\n")
            .chars()
            .take(240)
            .collect::<String>(),
    )
}

/// Build the Live action port for the host's shared speech service.
pub fn port(host: Host) -> Arc<dyn LiveActionPort> {
    Arc::new(Bridge::new(host))
}

#[derive(Clone)]
struct Bridge {
    host: Host,
    calls: Arc<Mutex<HashMap<Id, Call>>>,
    reads: Arc<tokio::sync::Semaphore>,
}

struct Call {
    scope: LiveScope,
    binding: scope::Binding,
    authority: Option<CallerAuthority>,
    pairing: Option<String>,
    jobs: HashMap<Id, Job>,
    events: HashMap<Id, (String, Id)>,
    updates: Option<mpsc::Sender<LiveUpdate>>,
    observing: bool,
    changes: watch::Sender<u64>,
    stop: watch::Sender<()>,
}

struct Job {
    work: Work,
    pending: Option<dispatch::Proposal>,
    receipt: Option<receipts::Receipt>,
    announced: u32,
}

impl Job {
    fn new(scope: &LiveScope, title: &str, activity: Activity) -> LiveResult<Self> {
        Ok(Self {
            work: Work {
                job_id: fresh()?,
                revision: 1,
                state: State::Proposed,
                target_ref: scope.selected.clone(),
                title: input(title)?,
                activity: Some(activity),
                summary: None,
                links: vec![],
                request_id: None,
                approval: None,
                actions: vec![],
                notice_id: None,
                result_code: None,
            },
            pending: None,
            receipt: None,
            announced: 0,
        })
    }
    fn transition(&mut self, state: State, summary: &str) {
        self.work.revision = self.work.revision.saturating_add(1);
        self.work.state = state;
        self.work.summary = short(summary);
        self.work.actions.clear();
        self.work.request_id = None;
        self.work.approval = None;
        self.work.notice_id = None;
    }
}
impl Call {
    fn insert(&mut self, job: Job) -> LiveResult<Work> {
        if self.jobs.len() >= 128 {
            return Err(Code::Limit);
        }
        let work = job.work.clone();
        self.jobs.insert(work.job_id.clone(), job);
        self.notify();
        Ok(work)
    }
    fn notify(&self) {
        self.changes.send_modify(|n| *n += 1);
    }
}

impl Bridge {
    fn new(host: Host) -> Self {
        Self {
            host,
            calls: Default::default(),
            reads: Arc::new(tokio::sync::Semaphore::new(8)),
        }
    }
}

#[async_trait::async_trait]
impl LiveActionPort for Bridge {
    fn may_send_to_vendor(&self, target: &str, receiver: &str) -> bool {
        Id::new(target)
            .and_then(|target| self.target(&target).ok())
            .is_some_and(|(card, _, _)| self.host.may_send_thread_to_id(&card.id, receiver))
    }
    fn may_send_page_text(&self, receiver: &str, linked: bool) -> bool {
        self.host.may_send_any_thread_to_id(receiver, linked)
    }
    fn may_quote_linked_chats(&self, receiver: &str) -> bool {
        self.host.may_send_every_workspace_app_to_id(receiver)
    }
    fn transfer_changes(&self) -> (u64, usize) {
        self.host.workspace_data_changes()
    }
    async fn resolve(
        &self,
        p: &LivePrincipal,
        revision: u32,
        target: &Id,
    ) -> LiveResult<LiveScope> {
        self.bind(p, revision, target)
    }
    async fn authorize(&self, s: &LiveScope, op: LivePermission) -> LiveResult<()> {
        self.with_call(s, |_| match op {
            LivePermission::SaveSummary => Err(Code::NotAllowed),
            // A proposal may be a read. Only prepare can create a write
            // proposal, and it requires the local owner independently.
            LivePermission::Decide | LivePermission::Cancel if !scope::writable(s) => {
                Err(Code::NotAllowed)
            }
            _ => Ok(()),
        })
    }
    async fn capabilities(&self, s: &LiveScope) -> LiveResult<LiveV2Features> {
        self.with_call(s, |_| {
            Ok(LiveV2Features {
                can_type: true,
                can_save_summary: false,
                playback_feedback: false,
                work_scopes: if scope::writable(s) {
                    vec![s.kind]
                } else {
                    vec![]
                },
                observations: vec![LiveV2Observation::Thread],
            })
        })
    }
    async fn read(&self, s: &LiveScope, r: LiveRead) -> LiveResult<Work> {
        self.project(s, r, None).await
    }
    async fn propose(&self, s: &LiveScope, event: &Id, goal: &Input) -> LiveResult<Work> {
        self.authorize(s, LivePermission::Propose).await?;
        if let Some((path, arg)) = reads::explicit(goal.as_str()) {
            let query = reads::query(s, path, arg)?;
            let fingerprint = receipts::digest(&["read", path, arg]);
            return self.project(s, query, Some((event, fingerprint))).await;
        }
        self.prepare(s, event, goal).await
    }
    async fn decide(
        &self,
        s: &LiveScope,
        event: &Id,
        request: &Id,
        decision: LiveDecision,
    ) -> LiveResult<Work> {
        self.authorize(s, LivePermission::Decide).await?;
        self.confirm(s, event, request, decision).await
    }
    async fn cancel(&self, s: &LiveScope, event: &Id, job: &Id) -> LiveResult<Work> {
        self.authorize(s, LivePermission::Cancel).await?;
        self.cancel_job(s, event, job).await
    }
    async fn subscribe(&self, s: &LiveScope) -> LiveResult<LiveSubscription> {
        let subscription = self.listen(s)?;
        if s.revision != 1 {
            return Ok(subscription);
        }
        let bridge = self.clone();
        let scope = s.clone();
        Ok(subscription.with_initial_context(async move { bridge.initial_context(&scope).await }))
    }
    async fn disconnect(&self, p: &LivePrincipal) {
        self.release(p)
    }
}
