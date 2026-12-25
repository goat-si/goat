//! Only a negative prompt acknowledgement permits replay. A model failure after
//! admission may already have changed the transcript or executed tools.
use super::*;
use crate::inline_image::{Recovery, SizeError, too_large};

pub(super) struct ImagePrompt {
    request: Value,
    recovery: Recovery,
    gate: Option<Arc<dyn SendGate>>,
    generation: u64,
}

pub(super) fn rejected(record: &Value) -> bool {
    let error = &record["error"];
    record["success"] == false
        && record["command"] == "prompt"
        && (error.as_str().is_some_and(too_large)
            || error["message"].as_str().is_some_and(too_large)
            || error["status"] == 413
            || error["statusCode"] == 413
            || error["code"] == 413)
}

/// The refusal's message, which may state the size limit.
pub(super) fn refusal(record: &Value) -> &str {
    let error = &record["error"];
    error
        .as_str()
        .or_else(|| error["message"].as_str())
        .unwrap_or_default()
}

impl PendingPrompt {
    fn image_slot(&mut self) -> Option<&mut Option<Box<ImagePrompt>>> {
        match self {
            Self::Start(slot) | Self::Steer(_, slot) => Some(slot),
            _ => None,
        }
    }
}

impl Shared {
    pub(super) fn retain_images(
        &mut self,
        id: &str,
        request: Value,
        gate: Option<Arc<dyn SendGate>>,
    ) {
        if request.pointer("/images/0").is_some()
            && let Some(slot) = self
                .pending_prompts
                .get_mut(id)
                .and_then(PendingPrompt::image_slot)
        {
            *slot = Some(Box::new(ImagePrompt {
                request,
                gate,
                generation: self.abort_generation,
                recovery: Recovery::default(),
            }));
        }
    }

    pub(super) fn take_image_prompt(&mut self, id: &str) -> Option<Box<ImagePrompt>> {
        let start = matches!(self.pending_prompts.get(id)?, PendingPrompt::Start(_));
        if self.exited
            || self.compacting
            || self.abort_pending
            || self.settled.is_some()
            || self.pending_prompts.len() != 1
            || !self.unread_steers.is_empty()
            || (start && (self.saw_activity || !self.start_user_pending))
        {
            return None;
        }
        let pending = self.pending_prompts.get_mut(id)?;
        let prompt = pending.image_slot()?.take()?;
        if start {
            *pending = PendingPrompt::ResizingStart;
        }
        Some(prompt)
    }
}

pub(super) enum RetryFailure {
    Declined(String),
    Exited,
}

impl From<String> for RetryFailure {
    fn from(reason: String) -> Self {
        Self::Declined(reason)
    }
}

impl ImagePrompt {
    pub(super) async fn retry(
        mut self,
        id: &str,
        refusal: &str,
        shared: &Mutex<Shared>,
        client: &Client,
        tx: &mpsc::UnboundedSender<EngineEvent>,
    ) -> Result<Option<String>, RetryFailure> {
        self.request = self
            .recovery
            .shrink(self.request, refusal)
            .await
            .map_err(|e| e.to_string())?;
        // Keep the pending slot while resizing. The caller
        // may time out, interrupt, or withdraw the send permit.
        let (permit, mut state) = tokio::time::timeout(
            TIMEOUT,
            turn_control::permitted_state(shared, client, self.gate.as_ref()),
        )
        .await
        .map_err(|_| SizeError::Processing.to_string())??;
        if state.exited
            || state.abort_pending
            || self.generation != state.abort_generation
            || state.pending_prompts.len() != 1
            || !state.pending_prompts.contains_key(id)
        {
            return Err(SizeError::Payload.to_string().into());
        }
        // A start gets a new acknowledgement watchdog. A steer keeps the
        // original id because the caller owns its timeout and cleanup.
        let start = matches!(
            state.pending_prompts.get(id),
            Some(PendingPrompt::ResizingStart)
        );
        let next = start.then(|| client.next_id());
        if let Some(next) = &next {
            self.request["id"] = Value::String(next.clone());
        }
        if client
            .conn
            .send_retry(&self.request, permit, TIMEOUT)
            .await
            .is_err()
        {
            // Delivery is uncertain. Drop the pending steer sender (Unknown)
            // and reject any further writes before releasing the state lock.
            let process = state.exit("Image retry delivery is unknown.", tx);
            drop(state);
            if let Some(process) = process {
                process.lock().await.kill_group();
            }
            return Err(RetryFailure::Exited);
        }
        if let Some(next) = next {
            state.pending_prompts.remove(id);
            state
                .pending_prompts
                .insert(next.clone(), PendingPrompt::Start(Some(Box::new(self))));
            Ok(Some(next))
        } else {
            if let Some(slot) = state
                .pending_prompts
                .get_mut(id)
                .and_then(PendingPrompt::image_slot)
            {
                *slot = Some(Box::new(self));
            }
            Ok(None)
        }
    }
}
