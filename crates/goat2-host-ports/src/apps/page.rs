//! The page of an app in the thread of an agent. Only a window can have one, so the host asks the windows of this computer
//! for it. Every window hears the request, and the first one that takes it opens the page, behind what the person looks at.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_contracts::goat_app::{GoatAppWebhookTarget, GoatAppWindowEvent};
use goat2_host_assets::artifact_render::AppPlace;
use goat2_host_kit::primitives::random_hex;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};

use super::requests::{AnswerPage, AppEvents, PageRefusal};
use super::{AppsHub, invalid, refusal};
use crate::api::{ErrorCode, SurfaceError};

/// How long the windows get to take a request, and the one that took it to have the page ready.
const TAKE: Duration = Duration::from_secs(3);
const READY: Duration = Duration::from_secs(10);
/// How long an agent waits for the windows to close a page. They give it 4 seconds to store its last change (appPages.ts), and
/// the timers of a hidden window can be a second late.
const CLOSED: Duration = Duration::from_secs(7);
/// How long a call waits for an earlier one that asks for the same page.
const IN_LINE: Duration = Duration::from_secs(27);
/// A window that loads again forgets what it took, so another one gets the request once more.
const OFFERS: usize = 2;
/// A window ends the page of an archived thread after a minute, in which the archive can be undone. The host makes sure of it.
const ARCHIVE_GRACE: Duration = Duration::from_secs(90);
/// More pages than any window keeps.
const MAX_PAGES: usize = 256;

/// What an agent wants of the page of its thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Want {
    /// It has to be there for a call. Nothing changes on screen.
    Ready,
    /// The thread shows it.
    Shown,
    Closed,
}

#[derive(Clone, Default)]
struct Answer {
    taken: bool,
    refused: Option<PageRefusal>,
}

type Lane = (String, Option<String>);

#[derive(Default)]
pub(super) struct PageRequests {
    asked: Mutex<HashMap<String, watch::Sender<Answer>>>,
    /// Two calls that need the same page at once ask for it only once.
    lanes: Mutex<HashMap<Lane, Weak<tokio::sync::Mutex<()>>>>,
}

/// A request that the windows may still answer.
struct Asked<'a>(&'a PageRequests, String, watch::Receiver<Answer>);

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        locked(&self.0.asked).remove(&self.1);
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl PageRequests {
    fn ask(&self) -> Asked<'_> {
        let id = random_hex(16);
        let (answer, answers) = watch::channel(Answer::default());
        locked(&self.asked).insert(id.clone(), answer);
        Asked(self, id, answers)
    }

    fn answer(&self, AnswerPage { request, refused }: AnswerPage) -> bool {
        let asked = locked(&self.asked);
        let Some(answer) = asked.get(&request) else {
            return false;
        };
        answer.send_if_modified(|answer| match refused {
            Some(why) => {
                answer.refused = Some(why);
                true
            }
            None => !std::mem::replace(&mut answer.taken, true),
        })
    }

    fn lane(&self, lane: Lane) -> Arc<tokio::sync::Mutex<()>> {
        let mut lanes = locked(&self.lanes);
        lanes.retain(|_, lane| lane.strong_count() > 0);
        if let Some(lane) = lanes.get(&lane).and_then(Weak::upgrade) {
            return lane;
        }
        let new = Arc::default();
        lanes.insert(lane, Arc::downgrade(&new));
        new
    }
}

fn no_window() -> Box<SurfaceError> {
    let message = "No GOAT window is open on this computer, and the page of an app needs one. Ask the person to open GOAT here, then call again.";
    refusal(ErrorCode::FailedPrecondition, "app_not_open", message)
}

fn not_ready() -> Box<SurfaceError> {
    let message = "A GOAT window is open on this computer, but the app was not ready there in time. Call again, or ask the person to look at the app.";
    refusal(ErrorCode::FailedPrecondition, "app_not_open", message)
}

fn refused(why: PageRefusal) -> Box<SurfaceError> {
    let (reason, message) = match why {
        PageRefusal::UnsavedInput => (
            "app_has_unsaved_input",
            "The person typed something in this page that the app has not stored yet, so it stays open. Ask the person to save or close it.",
        ),
        PageRefusal::OutdatedPage => (
            "app_page_outdated",
            "The app was changed, and the page in this thread still holds something of the person that is not stored. Ask the person to load it again.",
        ),
        PageRefusal::NotStored => (
            "app_change_not_stored",
            "The app is closed, but it did not confirm in time that its last change is stored. Open it again and check that change before you go on.",
        ),
    };
    refusal(ErrorCode::FailedPrecondition, reason, message)
}

pub(super) fn place(thread: Option<&str>) -> AppPlace<'_> {
    thread.map_or(AppPlace::AppsPage, AppPlace::Thread)
}

impl AppsHub {
    pub(super) fn page_is_open(&self, app_id: &str, thread: Option<&str>) -> bool {
        let render = self.parts.render.as_ref();
        render.is_some_and(|render| render.app_is_open(app_id, place(thread)))
    }

    /// Whether the page is there at all, also while it only finishes what it stores.
    pub(super) fn page_is_there(&self, app_id: &str, thread: Option<&str>) -> bool {
        let render = self.parts.render.as_ref();
        render.is_some_and(|render| render.app_is_there(app_id, place(thread)))
    }

    /// Whether a page may belong to `thread`: it is here and not archived.
    pub(super) fn has_thread(&self, thread: &str) -> bool {
        let thread_id = ThreadId::new(thread);
        (self.parts.waker).knows(&GoatAppWebhookTarget::Thread { thread_id })
    }

    /// Whether the page only finishes what it stores. An agent that works in it directly stops then, as no call reaches it.
    pub fn page_is_finishing(&self, app_id: &str, thread: &str) -> bool {
        self.page_is_there(app_id, Some(thread)) && !self.page_is_open(app_id, Some(thread))
    }

    /// Opens the page of an app in a thread for an agent that works in it directly, without its tools.
    pub async fn open_for_control(
        &self,
        app_id: &str,
        thread: &str,
    ) -> Result<(), Box<SurfaceError>> {
        let asked = self.ask_for_page(app_id, Some(thread), Want::Ready).await;
        asked.map(drop)
    }

    /// Asks the windows of this computer for the page of an app in `thread`, or on the Apps page without one, and waits
    /// until it is as the agent wants it. Answers how many windows were asked.
    pub(super) async fn ask_for_page(
        &self,
        app_id: &str,
        thread: Option<&str>,
        want: Want,
    ) -> Result<usize, Box<SurfaceError>> {
        let app = app_id.to_owned();
        let lane = (self.pages).lane((app.clone(), thread.map(str::to_owned)));
        let Ok(_one_at_a_time) = timeout(IN_LINE, lane.lock()).await else {
            return Err(not_ready());
        };
        if want == Want::Ready && self.page_is_open(app_id, thread) {
            return Ok(0);
        }
        for _ in 0..OFFERS {
            let mut asked = self.pages.ask();
            let windows = (self.windows).send(GoatAppWindowEvent::Page {
                request: asked.1.clone(),
                app_id: app.clone(),
                thread_id: thread.map(str::to_owned),
                open: want != Want::Closed,
                show: want == Want::Shown,
            });
            // An error only says that no window is open.
            let windows = windows.unwrap_or(0);
            if want == Want::Closed {
                let is_gone = self.until_page(&mut asked.2, app_id, thread, false, CLOSED);
                if !is_gone.await?
                    && self.page_is_there(app_id, thread)
                    && !self.page_is_open(app_id, thread)
                {
                    return Err(refused(PageRefusal::NotStored));
                }
                return Ok(windows);
            }
            if windows == 0 {
                return Err(no_window());
            }
            let answers = &mut asked.2;
            let answered = answers.wait_for(|answer| answer.taken || answer.refused.is_some());
            if timeout(TAKE, answered).await.is_err() {
                continue;
            }
            if (self.until_page(answers, app_id, thread, true, READY)).await? {
                return Ok(windows);
            }
        }
        Err(not_ready())
    }

    /// Waits until the page is open, or is gone, for at most `patience`. Answers whether it came so far.
    async fn until_page(
        &self,
        answers: &mut watch::Receiver<Answer>,
        app_id: &str,
        thread: Option<&str>,
        open: bool,
        patience: Duration,
    ) -> Result<bool, Box<SurfaceError>> {
        let deadline = Instant::now() + patience;
        loop {
            if let Some(why) = answers.borrow().refused {
                return Err(refused(why));
            }
            let is_so = match open {
                true => self.page_is_open(app_id, thread),
                false => !self.page_is_there(app_id, thread),
            };
            if is_so {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            sleep(Duration::from_millis(50)).await;
        }
    }

    /// A window takes a request, or says why its page stays as it is. Only the first window gets `taken`.
    pub(super) fn answer_page(&self, answer: AnswerPage) -> Value {
        json!({ "taken": self.pages.answer(answer) })
    }

    /// What the host has for the pages of one window, which waits for all of them at once.
    pub(super) async fn page_events(&self, request: AppEvents) -> Result<Value, Box<SurfaceError>> {
        let AppEvents { pages } = request;
        if pages.len() > MAX_PAGES {
            return Err(invalid("too many pages"));
        }
        let render = self.render()?;
        render.end_orphaned_apps(|thread| self.has_thread(thread), ARCHIVE_GRACE);
        Ok(json!({ "pages": render.app_events(&pages).await }))
    }
}

#[cfg(test)]
#[path = "page_tests.rs"]
pub(super) mod tests;
