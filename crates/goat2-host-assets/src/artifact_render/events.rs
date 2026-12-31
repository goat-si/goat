//! `POST /api/artifacts/storage/events`: what a shell passes on to its frame without being asked. A long
//! poll, because it works the same over loopback, Pen and the hosted web.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::storage::frame_source;
use super::{ArtifactRenderService, StorageAnswer, StorageRefusal};

/// The longest an answer without news takes.
const HOLD: Duration = Duration::from_secs(25);

impl ArtifactRenderService {
    /// `{value: {seq, reset, events}}`. Without `since` it answers at once, with the position to go on
    /// from. `reset`: changes were lost, so the frame has to read its keys again.
    pub async fn events(
        &self,
        bearer: Option<&str>,
        body: &[u8],
    ) -> Result<StorageAnswer, StorageRefusal> {
        let (handle, body) = self.frame_call(bearer, body)?;
        let token = bearer.unwrap_or_default();
        let kv = match &handle.app_id {
            None if !handle.capabilities.storage => return Err(StorageRefusal::NOT_GRANTED),
            None => self.store.kv(),
            Some(_) => self.apps.get().ok_or(StorageRefusal::NOT_FOUND)?.kv(),
        };
        let own = frame_source(token);
        let deadline = Instant::now() + HOLD;
        let mut changed = kv.changes().watch();
        let mut called = self.relay.watch();
        let _wait = self.relay.wait(token);
        self.renew(token);
        loop {
            changed.borrow_and_update();
            called.borrow_and_update();
            if !self.is_live(bearer, &handle) {
                return Err(StorageRefusal::STALE);
            }
            let since = body.since.unwrap_or(u64::MAX);
            let news = kv.changes().since(&handle.artifact_id, since);
            let reset = body.since.is_some() && news.missed;
            let mut events = self.relay.take(token);
            if handle.capabilities.storage {
                events.extend(news.changes.iter().map(|change| {
                    let source = match change.source.as_str() {
                        source if source == own => "self",
                        source if source.starts_with("frame:") => "frame",
                        source => source,
                    };
                    let subject = match &handle.app_id {
                        Some(app_id) => ("appId", app_id.as_str()),
                        None => ("artifactId", change.artifact_id.as_str()),
                    };
                    let mut event = json!({
                        "type": "kv_changed", "key": change.key, "rev": change.rev,
                        "op": change.op, "source": source,
                    });
                    event[subject.0] = Value::from(subject.1);
                    event
                }));
            }
            if body.since.is_none() || reset || !events.is_empty() || Instant::now() >= deadline {
                return Ok(StorageAnswer {
                    value: json!({ "value": { "seq": news.latest, "reset": reset, "events": events } }),
                    shell_origin: handle.shell_origin,
                });
            }
            tokio::select! {
                _ = changed.changed() => {}
                _ = called.changed() => {}
                () = tokio::time::sleep_until(deadline) => {}
            }
        }
    }
}
