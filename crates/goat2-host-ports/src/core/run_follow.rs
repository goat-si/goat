//! For whoever waits for a run of a thread: a run whose work goes on with another account is not the end
//! (goat-si/goat#7245). Waits, reply waits and the wakes of a launcher all ask here.

use std::sync::Arc;

use goat2_contracts::{LogEvent, LogLine, RequestOpened, RunFinished, ThreadId};
use goat2_host_engines::providers::Providers;
use goat2_host_store::ThreadStore;

use crate::api::{ReplyEnd, ReplyWatch, RunWatch};

#[derive(Clone, Copy)]
pub struct RunFollow<'a> {
    pub providers: &'a Providers,
    pub store: &'a Arc<dyn ThreadStore>,
    pub thread: &'a ThreadId,
}

impl RunFollow<'_> {
    /// Whether the work of a run that ended goes on, once that is decided.
    pub async fn goes_on(&self, end: &RunFinished) -> bool {
        let ended = (&end.run_id, &end.outcome);
        let next = self
            .providers
            .carried_on(self.store, self.thread, ended, None);
        next.await.is_some()
    }

    /// Feeds a run wait the next line and returns the end of the awaited work.
    pub async fn run(&self, watch: &mut RunWatch, event: &LogEvent) -> Option<RunFinished> {
        let end = watch.line(event)?;
        if self.goes_on(&end).await {
            watch.follow();
            return None;
        }
        Some(end)
    }

    /// Feeds a reply wait the next line and returns the end of the awaited work.
    pub async fn reply(&self, watch: &mut ReplyWatch, line: &LogLine) -> Option<ReplyEnd> {
        let end = watch.feed(line)?;
        if let ReplyEnd::Finished {
            run_id, outcome, ..
        } = &end
        {
            let (ended, input) = ((run_id, outcome), watch.input().cloned());
            let next = self
                .providers
                .carried_on(self.store, self.thread, ended, input.as_ref());
            if let Some(next) = next.await {
                watch.follow(run_id, next);
                return None;
            }
        }
        Some(end)
    }

    /// Whether a usage limit was settled without a person ([Providers::limit_passes]).
    pub async fn limit_passes(&self, request: &RequestOpened) -> bool {
        self.providers
            .limit_passes(self.store, self.thread, request)
            .await
    }

    /// Whether a request is open and waits for a person.
    pub async fn needs_person(&self, request: &RequestOpened) -> bool {
        !self.limit_passes(request).await
            && self.store.fold(self.thread).is_some_and(|fold| {
                let mut open = fold.open_requests.iter();
                open.any(|open| open.request_id == request.request_id)
            })
    }
}
