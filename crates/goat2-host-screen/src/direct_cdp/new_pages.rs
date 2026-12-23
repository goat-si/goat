//! Whose page a new page is.
//!
//! Chromium attaches a new page before it answers the `Target.createTarget` that made it, and an ordinary
//! `target="_blank"` link names no opener. So while GOAT is creating a page in a context, a page without
//! an opener there waits. Once no create is in flight, every waiting page GOAT did not create was opened
//! by a page of that context and is adopted (popup.rs).

use super::browser::Browser;
use super::browser_state::OpenError;
use super::transport::CdpError;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// How long after an unanswered create its page may still attach and is then discarded.
const LATE_PAGE_WINDOW: Duration = Duration::from_secs(30);

/// A page paused at its start, waiting for its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitingPage {
    pub(crate) target_id: String,
    pub(crate) session: String,
    pub(crate) context_id: String,
    /// Attached on about:blank, as every page GOAT creates is.
    pub(crate) blank: bool,
}

/// How a create ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Created {
    Target(String),
    /// The browser refused: it made no page.
    Refused,
    /// No answer in time, or nobody waited for it: a page may still attach.
    Unknown,
}

/// What to do with a page now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PageFate {
    /// GOAT created it, or may have: `claim` takes it or a later create settles it.
    Wait,
    Adopt(WaitingPage),
    /// The late page of a create nobody waits for any more.
    Discard(WaitingPage),
}

#[derive(Debug, Default)]
pub(crate) struct NewPages {
    waiting: HashMap<String, WaitingPage>,
    /// Targets GOAT created that nobody claimed yet.
    created: HashSet<String>,
    /// Creates in flight, per context.
    creating: HashMap<String, usize>,
    /// When each create without an answer was given up, per context, until its page shows up.
    unanswered: HashMap<String, Vec<Instant>>,
}

impl NewPages {
    /// A page without an opener attached in a known context.
    pub(crate) fn attached(&mut self, page: WaitingPage, now: Instant) -> PageFate {
        if self.created.contains(&page.target_id) || self.creating.contains_key(&page.context_id) {
            self.waiting.insert(page.target_id.clone(), page);
            return PageFate::Wait;
        }
        if page.blank && self.take_unanswered(&page.context_id, now) {
            return PageFate::Discard(page);
        }
        PageFate::Adopt(page)
    }

    fn take_unanswered(&mut self, context_id: &str, now: Instant) -> bool {
        let Some(given_up) = self.unanswered.get_mut(context_id) else {
            return false;
        };
        given_up.retain(|at| now.saturating_duration_since(*at) < LATE_PAGE_WINDOW);
        let taken = given_up.pop().is_some();
        if given_up.is_empty() {
            self.unanswered.remove(context_id);
        }
        taken
    }

    fn create_started(&mut self, context_id: &str) {
        *self.creating.entry(context_id.to_owned()).or_insert(0) += 1;
    }

    /// A create ended. Answers what becomes of the pages that waited for it.
    fn create_ended(&mut self, context_id: &str, outcome: Created, now: Instant) -> Vec<PageFate> {
        match outcome {
            Created::Target(target) => {
                self.created.insert(target);
            }
            Created::Refused => {}
            Created::Unknown => self
                .unanswered
                .entry(context_id.to_owned())
                .or_default()
                .push(now),
        }
        if let Some(count) = self.creating.get_mut(context_id) {
            *count -= 1;
            if *count > 0 {
                return Vec::new();
            }
            self.creating.remove(context_id);
        }
        let strays: Vec<String> = self
            .waiting
            .values()
            .filter(|p| p.context_id == context_id && !self.created.contains(&p.target_id))
            .map(|p| p.target_id.clone())
            .collect();
        let mut fates = Vec::with_capacity(strays.len());
        for target in strays {
            if let Some(page) = self.waiting.remove(&target) {
                fates.push(self.attached(page, now));
            }
        }
        fates
    }

    /// Takes the session of a page GOAT created, once it attached.
    pub(crate) fn claim(&mut self, target_id: &str) -> Option<String> {
        let page = self.waiting.remove(target_id)?;
        self.created.remove(target_id);
        Some(page.session)
    }

    /// The target closed, crashed or will not be claimed.
    pub(crate) fn forget(&mut self, target_id: &str) {
        self.waiting.remove(target_id);
        self.created.remove(target_id);
    }

    /// Whether a page of this context still waits, so the context may not be disposed.
    pub(crate) fn uses(&self, context_id: &str) -> bool {
        self.creating.contains_key(context_id)
            || self.waiting.values().any(|p| p.context_id == context_id)
    }

    pub(crate) fn context_gone(&mut self, context_id: &str) {
        self.unanswered.remove(context_id);
    }
}

/// One create in flight. Dropping it without an outcome (an open given up halfway) counts as unanswered, so
/// no page of the context waits forever.
pub(crate) struct CreateInFlight {
    browser: Arc<Browser>,
    context_id: String,
    outcome: Created,
}

impl CreateInFlight {
    pub(crate) fn start(browser: &Arc<Browser>, context_id: &str) -> Self {
        browser
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .new_pages
            .create_started(context_id);
        Self {
            browser: browser.clone(),
            context_id: context_id.to_owned(),
            outcome: Created::Unknown,
        }
    }

    pub(crate) fn created(mut self, target_id: &str) {
        self.outcome = Created::Target(target_id.to_owned());
    }

    pub(crate) fn failed(mut self, error: &CdpError) {
        if matches!(error, CdpError::Protocol { .. }) {
            self.outcome = Created::Refused;
        }
    }
}

impl Drop for CreateInFlight {
    fn drop(&mut self) {
        let outcome = std::mem::replace(&mut self.outcome, Created::Unknown);
        let fates = self
            .browser
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .new_pages
            .create_ended(&self.context_id, outcome, Instant::now());
        for fate in fates {
            self.browser.settle_page(fate);
        }
    }
}

impl Browser {
    /// Adopts or discards a page, or wakes the open that waits for it.
    pub(crate) fn settle_page(self: &Arc<Self>, fate: PageFate) {
        let browser = self.clone();
        // Without a runtime the host is stopping, and the browser goes with it.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        match fate {
            PageFate::Wait => self.attached.notify_waiters(),
            PageFate::Adopt(page) => {
                runtime.spawn(browser.adopt_popup(
                    page.target_id,
                    page.session,
                    page.context_id,
                    None,
                ));
            }
            PageFate::Discard(page) => {
                runtime.spawn(async move {
                    browser.discard_popup(&page.session, &page.target_id).await;
                });
            }
        }
    }

    /// The session of a page GOAT created, once it attached.
    pub(crate) async fn claim_page(
        &self,
        target_id: &str,
        deadline: Instant,
    ) -> Result<String, OpenError> {
        loop {
            let notified = self.attached.notified();
            let session = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .new_pages
                .claim(target_id);
            if let Some(session) = session {
                return Ok(session);
            }
            if self.is_closed() {
                return Err(OpenError::Unavailable);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Err(OpenError::Expired);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(target: &str, blank: bool) -> WaitingPage {
        WaitingPage {
            target_id: target.to_owned(),
            session: format!("s-{target}"),
            context_id: "ctx".to_owned(),
            blank,
        }
    }

    #[test]
    fn a_page_nobody_is_creating_is_adopted_at_once() {
        let mut pages = NewPages::default();
        let link = page("link", false);
        assert_eq!(
            pages.attached(link.clone(), Instant::now()),
            PageFate::Adopt(link)
        );
    }

    #[test]
    fn pages_wait_for_every_create_and_only_the_strays_are_adopted() {
        let (mut pages, now) = (NewPages::default(), Instant::now());
        pages.create_started("ctx");
        pages.create_started("ctx");
        for target in ["mine-1", "link", "mine-2"] {
            assert_eq!(pages.attached(page(target, true), now), PageFate::Wait);
        }
        assert!(pages.uses("ctx"));
        assert_eq!(
            pages.create_ended("ctx", Created::Target("mine-1".to_owned()), now),
            vec![]
        );
        assert_eq!(
            pages.create_ended("ctx", Created::Target("mine-2".to_owned()), now),
            vec![PageFate::Adopt(page("link", true))]
        );
        assert_eq!(pages.claim("mine-1").as_deref(), Some("s-mine-1"));
        assert_eq!(pages.claim("mine-2").as_deref(), Some("s-mine-2"));
        assert_eq!(pages.claim("link"), None);
        assert!(!pages.uses("ctx"));
    }

    #[test]
    fn a_created_page_that_attaches_after_the_reply_is_still_ours() {
        let (mut pages, now) = (NewPages::default(), Instant::now());
        pages.create_started("ctx");
        assert_eq!(
            pages.create_ended("ctx", Created::Target("mine".to_owned()), now),
            vec![]
        );
        assert_eq!(pages.attached(page("mine", true), now), PageFate::Wait);
        assert!(pages.claim("mine").is_some());
    }

    #[test]
    fn the_late_page_of_an_unanswered_create_is_discarded_once_and_only_for_a_while() {
        let (mut pages, now) = (NewPages::default(), Instant::now());
        pages.create_started("ctx");
        assert_eq!(pages.create_ended("ctx", Created::Unknown, now), vec![]);
        let link = page("link", false);
        assert_eq!(pages.attached(link.clone(), now), PageFate::Adopt(link));
        let late = page("late", true);
        assert_eq!(pages.attached(late.clone(), now), PageFate::Discard(late));
        let next = page("next", true);
        assert_eq!(pages.attached(next.clone(), now), PageFate::Adopt(next));
        pages.create_started("ctx");
        pages.create_ended("ctx", Created::Unknown, now);
        let old = page("old", true);
        assert_eq!(
            pages.attached(old.clone(), now + LATE_PAGE_WINDOW),
            PageFate::Adopt(old)
        );
    }

    #[test]
    fn an_unanswered_create_discards_its_own_page_that_already_waited() {
        let (mut pages, now) = (NewPages::default(), Instant::now());
        pages.create_started("ctx");
        pages.attached(page("mine", true), now);
        assert_eq!(
            pages.create_ended("ctx", Created::Unknown, now),
            vec![PageFate::Discard(page("mine", true))]
        );
    }

    #[test]
    fn a_refused_create_made_no_page_so_a_blank_one_is_a_links() {
        let (mut pages, now) = (NewPages::default(), Instant::now());
        pages.create_started("ctx");
        assert_eq!(pages.create_ended("ctx", Created::Refused, now), vec![]);
        let link = page("link", true);
        assert_eq!(pages.attached(link.clone(), now), PageFate::Adopt(link));
    }
}
