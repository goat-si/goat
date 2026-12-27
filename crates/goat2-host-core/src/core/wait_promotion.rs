//! Signals that release waits when a person queues a new bot input.

use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use goat2_contracts::{InputId, RunId, ThreadId};
use tokio::sync::oneshot;

use super::Host;

#[derive(Clone, Debug)]
pub enum PromotionReason {
    QueuedFollowUp,
}

#[derive(Clone, Debug)]
pub struct PromotionSignal {
    pub reason: PromotionReason,
    pub trigger_input_id: InputId,
}

#[derive(Clone, Copy, Debug)]
pub enum InflightWaitKind {
    Child,
    RunEnd,
    Reply,
    Remote,
    StartWait,
}

struct RegisteredWait {
    id: u64,
    run_id: RunId,
    _kind: InflightWaitKind,
    child: Option<ThreadId>,
    detached: Arc<AtomicBool>,
    tx: oneshot::Sender<PromotionSignal>,
}

#[derive(Default)]
pub(crate) struct WaitPromotionHub {
    next_id: u64,
    by_caller: HashMap<ThreadId, Vec<RegisteredWait>>,
    background_tasks: Vec<tokio::task::JoinHandle<()>>,
    background_stopping: bool,
}

pub struct InflightWaitGuard {
    host: Host,
    caller: ThreadId,
    id: u64,
    detached: Arc<AtomicBool>,
}

impl InflightWaitGuard {
    pub fn detached_flag(&self) -> Arc<AtomicBool> {
        self.detached.clone()
    }
}

/// A wait that goes on after its run stopped waiting. Dropped: it wakes nobody any more.
pub struct BackgroundWait {
    host: Host,
    caller: ThreadId,
    id: String,
}

impl BackgroundWait {
    pub async fn wake(self, target: &ThreadId, result: serde_json::Value) {
        (self.host)
            .wake_waited(&self.caller, target, result, &self.id)
            .await
    }
}

impl Drop for BackgroundWait {
    fn drop(&mut self) {
        self.host.bot_runtime().work_ended(&self.host, &self.id);
    }
}

impl Drop for InflightWaitGuard {
    fn drop(&mut self) {
        let mut hub = self
            .host
            .inner
            .child_waits
            .inflight_waits
            .lock()
            .expect("inflight_waits");
        if let Some(waits) = hub.by_caller.get_mut(&self.caller) {
            waits.retain(|wait| wait.id != self.id);
            if waits.is_empty() {
                hub.by_caller.remove(&self.caller);
            }
        }
    }
}

impl Host {
    pub fn spawn_background_wait(
        &self,
        future: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        let mut hub = self
            .inner
            .child_waits
            .inflight_waits
            .lock()
            .expect("inflight_waits");
        if hub.background_stopping {
            return;
        }
        hub.background_tasks.retain(|task| !task.is_finished());
        hub.background_tasks.push(tokio::spawn(future));
    }

    pub(crate) async fn shutdown_background_waits(&self) {
        let tasks = {
            let mut hub = self
                .inner
                .child_waits
                .inflight_waits
                .lock()
                .expect("inflight_waits");
            hub.background_stopping = true;
            std::mem::take(&mut hub.background_tasks)
        };
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = task.await;
        }
    }

    pub fn completion_wake_covered(
        &self,
        caller: &ThreadId,
        target: &ThreadId,
        peer: Option<&str>,
    ) -> bool {
        (peer.is_none()
            && self
                .inner
                .store
                .card(target)
                .and_then(|card| card.parent)
                .is_some_and(|parent| &parent.thread_id == caller))
            || self
                .inner
                .mesh
                .remote_dispatch()
                .completion_wake_covered(caller, target, peer)
    }

    /// A wait of `run` goes on in the background. Its wake goes on from where that run stood.
    pub fn background_wait(&self, caller: &ThreadId, run: &RunId) -> BackgroundWait {
        let id = crate::util::new_id("bgwait");
        (self.bot_runtime()).work_started(self, caller, Some(run), &id);
        BackgroundWait {
            host: self.clone(),
            caller: caller.clone(),
            id,
        }
    }

    pub async fn wake_wait_completion(
        &self,
        caller: &ThreadId,
        target: &ThreadId,
        result: serde_json::Value,
    ) {
        let id = crate::util::new_id("wake");
        self.wake_waited(caller, target, result, &id).await
    }

    async fn wake_waited(
        &self,
        caller: &ThreadId,
        target: &ThreadId,
        result: serde_json::Value,
        id: &str,
    ) {
        self.carry_private_output(target, caller);
        // This input names no source, and no tool result screens it, so the check is here.
        let result = match self.admit_into_thread(caller, [target]) {
            Ok(()) => result.to_string(),
            Err(_) => super::workspace_relay::WITHHELD.to_owned(),
        };
        let input = super::actor::NewInput {
            mode: Some(goat2_contracts::InputMode::Followup),
            ..super::actor::NewInput::system(
                format!("Background wait for thread {target} completed:\n{result}"),
                format!("background-wait:{id}"),
            )
        };
        // This is a host-observed result, not a write by the waiting agent. Do not attach the
        // agent call's task-local brain deadline to the host's completion notification.
        let (tx, rx) = oneshot::channel();
        if !self.send(caller, super::actor::Msg::Wake(input, tx)) {
            tracing::warn!(thread = %caller, "background wait wake target was not found");
            return;
        }
        match rx.await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::warn!(thread = %caller, reason = ?error.code, "background wait wake was refused")
            }
            Err(_) => tracing::warn!(thread = %caller, "background wait wake actor stopped"),
        }
    }

    pub fn register_inflight_wait(
        &self,
        caller: &ThreadId,
        run: &RunId,
        kind: InflightWaitKind,
        child: Option<&ThreadId>,
    ) -> (InflightWaitGuard, oneshot::Receiver<PromotionSignal>) {
        let (tx, rx) = oneshot::channel();
        let detached = Arc::new(AtomicBool::new(false));
        let mut hub = self
            .inner
            .child_waits
            .inflight_waits
            .lock()
            .expect("inflight_waits");
        let id = hub.next_id;
        hub.next_id = hub.next_id.checked_add(1).expect("wait id overflow");
        hub.by_caller
            .entry(caller.clone())
            .or_default()
            .push(RegisteredWait {
                id,
                run_id: run.clone(),
                _kind: kind,
                child: child.cloned(),
                detached: detached.clone(),
                tx,
            });
        (
            InflightWaitGuard {
                host: self.clone(),
                caller: caller.clone(),
                id,
                detached,
            },
            rx,
        )
    }

    pub fn promote_inflight_waits(
        &self,
        caller: &ThreadId,
        run: &RunId,
        input_id: InputId,
    ) -> usize {
        let mut hub = self
            .inner
            .child_waits
            .inflight_waits
            .lock()
            .expect("inflight_waits");
        let Some(waits) = hub.by_caller.get_mut(caller) else {
            return 0;
        };
        let mut promoted = 0;
        let mut children = Vec::new();
        waits.retain_mut(|wait| {
            if &wait.run_id != run {
                return true;
            }
            // Move the sender out without sending to waits belonging to another run.
            let (placeholder, _) = oneshot::channel();
            let sender = std::mem::replace(&mut wait.tx, placeholder);
            wait.detached.store(true, Ordering::Release);
            if sender
                .send(PromotionSignal {
                    reason: PromotionReason::QueuedFollowUp,
                    trigger_input_id: input_id.clone(),
                })
                .is_ok()
            {
                promoted += 1;
                if let Some(child) = &wait.child {
                    children.push(child.clone());
                }
            } else {
                wait.detached.store(false, Ordering::Release);
            }
            false
        });
        if waits.is_empty() {
            hub.by_caller.remove(caller);
        }
        drop(hub);
        for child in children {
            self.detach_wait_mode_child(caller, run, &child);
        }
        promoted
    }
}
