//! `POST /api/artifacts/storage/events`: what a shell passes on to its frame without being asked. A long
//! poll, because it works the same over loopback, Pen and the hosted web.

use std::time::Duration;

use goat2_host_store::artifacts::kv::KvChange;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::storage::frame_source;
use super::{ArtifactRenderService, Handle, StorageAnswer, StorageRefusal};

/// The longest an answer without news takes.
const HOLD: Duration = Duration::from_secs(25);

/// One page of a window that waits for all of its pages at once.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageWait {
    pub bridge_handle: String,
    pub frame_generation: u64,
    pub since: u64,
    /// The calls that the page was given already.
    #[serde(default)]
    pub calls: Vec<String>,
}

/// What there is to tell a page. `page` is its place in the request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", untagged)]
pub enum PageNews {
    Events {
        page: usize,
        seq: u64,
        reset: bool,
        events: Vec<Value>,
    },
    /// The page has no session any more.
    Refused { page: usize, code: &'static str },
}

/// `changes` of the storage in the words of the frame of `token`.
fn told(handle: &Handle, token: &str, changes: &[KvChange]) -> Vec<Value> {
    if !handle.capabilities.storage {
        return Vec::new();
    }
    let own = frame_source(token);
    let told = changes.iter().map(|change| {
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
    });
    told.collect()
}

impl ArtifactRenderService {
    /// Waits until there is something to tell one of `pages`, and answers for every page that it concerns. A page that
    /// has ended never holds up the others.
    pub async fn app_events(&self, pages: &[PageWait]) -> Vec<PageNews> {
        let Some(apps) = self.apps.get() else {
            return Vec::new();
        };
        let kv = apps.kv();
        let deadline = Instant::now() + HOLD;
        let mut changed = kv.changes().watch();
        let mut called = self.relay.watch();
        let live = pages.iter().map(|page| page.bridge_handle.clone());
        let _wait = self.relay.wait(live.collect());
        for page in pages {
            self.renew(&page.bridge_handle);
        }
        loop {
            changed.borrow_and_update();
            called.borrow_and_update();
            let mut news = Vec::new();
            for (at, page) in pages.iter().enumerate() {
                let token = page.bridge_handle.as_str();
                let handle = match self.handle(Some(token)) {
                    Ok((handle, current))
                        if handle.app_id.is_some()
                            && page.frame_generation == handle.generation
                            && current == Some(handle.generation)
                            && self.is_live(Some(token), &handle) =>
                    {
                        handle
                    }
                    Ok(_) => {
                        let code = StorageRefusal::STALE.code;
                        news.push(PageNews::Refused { page: at, code });
                        continue;
                    }
                    Err(refused) => {
                        let code = refused.code;
                        news.push(PageNews::Refused { page: at, code });
                        continue;
                    }
                };
                let changes = kv.changes().since(&handle.artifact_id, page.since);
                let mut events = self.relay.take(token, Some(&page.calls));
                events.extend(told(&handle, token, &changes.changes));
                // A new page learns from where to go on.
                if changes.missed || !events.is_empty() || (page.since == 0 && changes.latest > 0) {
                    news.push(PageNews::Events {
                        page: at,
                        seq: changes.latest,
                        reset: changes.missed,
                        events,
                    });
                }
            }
            if !news.is_empty() || Instant::now() >= deadline {
                return news;
            }
            tokio::select! {
                _ = changed.changed() => {}
                _ = called.changed() => {}
                () = tokio::time::sleep_until(deadline) => {}
            }
        }
    }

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
        let deadline = Instant::now() + HOLD;
        let mut changed = kv.changes().watch();
        let mut called = self.relay.watch();
        let _wait = self.relay.wait(vec![token.to_owned()]);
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
            let mut events = self.relay.take(token, None);
            events.extend(told(&handle, token, &news.changes));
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
