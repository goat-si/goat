//! The moving picture of a headless tab: one paced `Page.startScreencast` (adapted from ovis-sh/ovis, MIT, see
//! docs/PROVENANCE.md). One task owns it. It runs while somebody holds a [CastFeed], so a page nobody looks at
//! sends nothing, and ends when the tab closes, gets another session, goes behind another tab or is refused.

use super::{LIVE_FRAME_MAX_BYTES, attached, encode_live_jpeg_with_cap};
use crate::direct_cdp::browser::{Browser, State};
use crate::direct_cdp::script_effect::watching;
use crate::direct_cdp::tab::{DEFAULT_VIEWPORT, TabEntry, TabLifecycleState, call_while};
use crate::direct_cdp::transport::CdpTarget;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use goat2_contracts::PreviewFrameMime;
use goat2_contracts::screen_relay::ScreenTabRef;
use image::ImageFormat;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// Chrome draws no more than three pictures ahead of their acknowledgements. Held back this long, they come
/// evenly at 45 to 60 a second.
const ACK_DELAY: Duration = Duration::from_millis(33);
/// How long a page rests before it is taken sharp, and the longest that grows to while that shows nothing new.
const REST: Duration = Duration::from_millis(200);
const MOST_REST: Duration = Duration::from_millis(1_600);
const CHECK_EVERY: Duration = Duration::from_millis(500);
/// Pictures of a wrong size for longer than this end the cast.
const STRAYS_LAST: Duration = Duration::from_secs(1);
/// Chrome times a frame by when it expects to show it, a little ahead of when it took it from the page.
pub(crate) const DISPLAY_LEAD: Duration = Duration::from_millis(50);
const CALL_BUDGET: Duration = Duration::from_secs(1);
const JPEG_QUALITY: u8 = 65;
/// Of a moving page while the line of everybody who looks is too slow.
const LOW_JPEG_QUALITY: u8 = 40;
const QUALITY_STAYS: Duration = Duration::from_secs(2);
const WEBP_QUALITY: u8 = 80;
/// Of a resting page that is made smaller for its viewer.
const REST_JPEG_QUALITY: u8 = 85;
const MAX_HEIGHT: u32 = 4_096;

static NEXT_PICTURE: AtomicU64 = AtomicU64::new(1);

/// One picture of the page.
pub struct CastPicture {
    pub(crate) id: u64,
    /// The [CastFeed::look_again] it answers: it was drawn after that call.
    pub(crate) look: u64,
    /// A person held the tab when it was drawn.
    pub(crate) held: bool,
    pub(crate) image: CastImage,
    pub(crate) viewport: (u32, u32),
    pub(crate) captured_at: u64,
}

/// An encoded picture within the limits of a live frame.
pub(crate) struct CastImage {
    pub(crate) mime: PreviewFrameMime,
    pub(crate) base64: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Somebody looks at the tab for as long as this lives.
pub struct CastFeed {
    pub(crate) asks: mpsc::UnboundedSender<u64>,
    pub(crate) looks: Arc<AtomicU64>,
    pub(crate) pictures: watch::Receiver<Option<Arc<CastPicture>>>,
    /// Held while the line of this feed keeps up. The cast lowers its quality once no feed holds it.
    pub(crate) keeps_up: Option<Arc<()>>,
    pub(crate) line: Weak<()>,
}

impl CastFeed {
    pub(crate) fn set_crowded(&mut self, crowded: bool) {
        if crowded == self.keeps_up.is_some() {
            self.keeps_up = self.line.upgrade().filter(|_| !crowded);
        }
    }

    /// Asks for the page as it is from now on. Only pictures with at least the answered number are.
    pub(crate) fn look_again(&self) -> u64 {
        let look = self.looks.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.asks.send(look);
        look
    }

    pub(crate) fn picture(&mut self) -> Option<Arc<CastPicture>> {
        self.pictures.borrow_and_update().clone()
    }

    /// Waits for another picture. False once the cast has ended.
    pub(crate) async fn changed(&mut self) -> bool {
        self.pictures.changed().await.is_ok()
    }
}

/// What a tab knows of its running cast.
pub(crate) struct CastSlot {
    /// Frames, or None once the tab is behind another one.
    events: mpsc::UnboundedSender<Option<Value>>,
    asks: mpsc::WeakUnboundedSender<u64>,
    looks: Arc<AtomicU64>,
    pictures: watch::Receiver<Option<Arc<CastPicture>>>,
    line: Weak<()>,
    width: u32,
    local_owner: bool,
}

impl CastSlot {
    /// Takes a screencast event of the tab's own session.
    pub(crate) fn hear(&self, method: &str, params: &Value) {
        let is_frame = method == "Page.screencastFrame";
        if is_frame || params["visible"] == json!(false) {
            let _ = self.events.send(is_frame.then(|| params.clone()));
        }
    }

    fn feed(&self, asks: mpsc::UnboundedSender<u64>) -> CastFeed {
        CastFeed {
            asks,
            looks: self.looks.clone(),
            pictures: self.pictures.clone(),
            keeps_up: self.line.upgrade(),
            line: self.line.clone(),
        }
    }
}

/// The pictures of `tab`, at most `width` pixels wide. None when it cannot be cast, or is being cast at another
/// width: its viewer polls then.
pub(crate) fn open(browser: &Arc<Browser>, tab: &ScreenTabRef, width: u32) -> Option<CastFeed> {
    open_with_options(browser, tab, width, false)
}

pub(crate) fn open_with_options(
    browser: &Arc<Browser>,
    tab: &ScreenTabRef,
    width: u32,
    local_owner: bool,
) -> Option<CastFeed> {
    let (feed, task) = browser.with_tab(tab.tab_id.as_str(), |entry| {
        if entry.thread_key != tab.thread_id.as_str() || entry.generation != tab.generation {
            return None;
        }
        let tab_now = TabNow::of(browser, entry, local_owner)?;
        if let Some(slot) = &entry.live.cast
            && let Some(asks) = slot.asks.upgrade()
        {
            return (slot.width == width && slot.local_owner == local_owner)
                .then(|| (slot.feed(asks), None));
        }
        let (events_tx, events) = mpsc::unbounded_channel();
        let (asks_tx, asks) = mpsc::unbounded_channel();
        let (shown, pictures) = watch::channel(None);
        let line = Arc::new(());
        let slot = CastSlot {
            events: events_tx,
            asks: asks_tx.downgrade(),
            looks: Arc::default(),
            pictures,
            line: Arc::downgrade(&line),
            width,
            local_owner,
        };
        let task = CastTask {
            browser: Arc::downgrade(browser),
            tab_id: entry.tab_id.clone(),
            session: entry.session_id.clone(),
            external_tab_id: tab_now.external_tab_id,
            local_owner,
            last_size: None,
            slot: slot.events.downgrade(),
            events,
            asks,
            shown,
            line,
            is_low: false,
            quality_until: Instant::now(),
            width,
            look: 0,
            drawn_since: 0,
            acks: VecDeque::new(),
            stray_since: None,
            settle_at: None,
            patience: REST,
            last: String::new(),
        };
        let feed = slot.feed(asks_tx);
        entry.live.cast = Some(slot);
        Some((feed, Some(task)))
    })??;
    if let Some(task) = task {
        tokio::spawn(task.run());
    }
    Some(feed)
}

/// What the tab is while a picture of it arrives.
struct TabNow {
    session: String,
    external_tab_id: Option<i64>,
    /// The CSS size the page was given.
    size: (u32, u32),
    held: bool,
    held_until: u64,
    /// The page answers no capture while a dialog is open.
    has_dialog: bool,
    is_loading: bool,
    op_lock: Arc<tokio::sync::Mutex<()>>,
}

impl TabNow {
    /// None for a tab that may not be shown this way.
    fn of(browser: &Browser, tab: &TabEntry, local_owner: bool) -> Option<Self> {
        let grants = browser.grant_session_for(&tab.thread_key);
        let is_open = matches!(
            tab.lifecycle_state,
            TabLifecycleState::Attached | TabLifecycleState::DetachedIdle
        ) || (local_owner
            && tab.external_tab_id.is_some()
            && matches!(
                &tab.lifecycle_state,
                TabLifecycleState::UserInControl { reason } if reason != "canceled_by_user"
            ));
        if !is_open
            || (tab.external_tab_id.is_some() && !local_owner)
            || (tab.external_tab_id.is_some() && attached::is_internal_or_private_url(&tab.url))
            || (browser.policy)().refusal(&tab.url).is_some()
            || browser
                .origin_grants
                .check_origin(grants, &tab.url)
                .is_err()
        {
            return None;
        }
        let emulated = tab.emulation.as_ref().and_then(|e| e.get("viewport"));
        let edge = |key: &str| {
            emulated
                .and_then(|view| view[key].as_u64())
                .and_then(|n| u32::try_from(n).ok())
        };
        Some(Self {
            session: tab.session_id.clone(),
            external_tab_id: tab.external_tab_id,
            size: edge("width")
                .zip(edge("height"))
                .unwrap_or(DEFAULT_VIEWPORT),
            held: tab.live.active,
            held_until: tab.live.held_until,
            has_dialog: tab.dialog.is_some(),
            is_loading: tab.nav_phase == "loading",
            op_lock: tab.op_lock.clone(),
        })
    }
}

struct CastTask {
    browser: Weak<Browser>,
    tab_id: String,
    session: String,
    external_tab_id: Option<i64>,
    local_owner: bool,
    last_size: Option<(u32, u32)>,
    slot: mpsc::WeakUnboundedSender<Option<Value>>,
    events: mpsc::UnboundedReceiver<Option<Value>>,
    asks: mpsc::UnboundedReceiver<u64>,
    shown: watch::Sender<Option<Arc<CastPicture>>>,
    /// See [CastFeed::keeps_up].
    line: Arc<()>,
    is_low: bool,
    /// The quality stays as it is until then.
    quality_until: Instant,
    width: u32,
    look: u64,
    /// Only frames from then on (microseconds) are shown: the last new look, then the last frame.
    drawn_since: u64,
    /// Frames to acknowledge, and when.
    acks: VecDeque<(Instant, i64)>,
    stray_since: Option<Instant>,
    settle_at: Option<Instant>,
    patience: Duration,
    /// The last frame, as Chrome sent it.
    last: String,
}

impl CastTask {
    async fn run(mut self) {
        loop {
            let check_at = Instant::now() + CHECK_EVERY;
            let ack_at = self.acks.front().map(|(at, _)| *at);
            let goes_on = tokio::select! {
                biased;
                ask = self.asks.recv() => match ask {
                    Some(look) => self.restart(look).await,
                    None => false,
                },
                () = tokio::time::sleep_until(ack_at.unwrap_or(check_at)), if ack_at.is_some() => {
                    self.acknowledge();
                    true
                }
                event = self.events.recv() => self.event(event.flatten()).await,
                () = tokio::time::sleep_until(self.settle_at.unwrap_or(check_at)), if self.settle_at.is_some() => {
                    self.settle().await
                }
                () = tokio::time::sleep_until(check_at) => self.now().is_some(),
            };
            if !goes_on {
                break;
            }
        }
        self.call("Page.stopScreencast", json!({})).await;
        if let Some(browser) = self.browser.upgrade() {
            browser.with_tab(&self.tab_id, |tab| {
                if self.owns(tab) {
                    tab.live.cast = None;
                }
            });
        }
    }

    /// False once another cast of the tab has begun.
    fn owns(&self, tab: &TabEntry) -> bool {
        let (own, slot) = (self.slot.upgrade(), tab.live.cast.as_ref());
        own.zip(slot)
            .is_some_and(|(own, slot)| slot.events.same_channel(&own))
    }

    fn target(&self) -> CdpTarget {
        match self.external_tab_id {
            Some(id) => CdpTarget::chrome_tab(id, None),
            None => CdpTarget::session(self.session.clone()),
        }
    }

    /// A call for this cast's own screencast, never sent into the one that came after it.
    async fn call(&self, method: &str, params: Value) -> Option<Value> {
        let (browser, until) = (self.browser.upgrade()?, Instant::now() + CALL_BUDGET);
        let target = self.target();
        let call = async {
            if self.external_tab_id.is_some() {
                watching(browser.call_target(&target, method, params, until)).await
            } else {
                browser.call_target(&target, method, params, until).await
            }
        };
        let is_own = |state: &mut State| {
            let tab = state.tabs.get(&self.tab_id);
            tab.is_some_and(|tab| self.owns(tab))
        };
        call_while(&browser, call, is_own).await?.ok()
    }

    /// The tab, while it is still the one this cast was started on.
    fn now(&self) -> Option<TabNow> {
        let browser = self.browser.upgrade()?;
        browser
            .with_tab(&self.tab_id, |tab| {
                TabNow::of(&browser, tab, self.local_owner)
            })
            .flatten()
            .filter(|now| now.session == self.session)
    }

    /// Chrome takes no second start, and a new one draws the page as it is now even when it rests.
    async fn restart(&mut self, look: u64) -> bool {
        self.look = self.look.max(look);
        while let Ok(newer) = self.asks.try_recv() {
            self.look = self.look.max(newer);
        }
        self.acks.clear();
        self.stray_since = None;
        self.last.clear();
        self.patience = REST;
        if self.now().is_none() {
            return false;
        }
        self.call("Page.stopScreencast", json!({})).await;
        // No frame of the screencast that ended is timed this late, and every one of the next is.
        self.drawn_since = now_micros() + DISPLAY_LEAD.as_micros() as u64;
        tokio::time::sleep(DISPLAY_LEAD + DISPLAY_LEAD / 5).await;
        self.start().await
    }

    async fn start(&mut self) -> bool {
        let quality = if self.is_low {
            LOW_JPEG_QUALITY
        } else {
            JPEG_QUALITY
        };
        let start = json!({
            "format": "jpeg", "quality": quality, "maxWidth": self.width, "maxHeight": MAX_HEIGHT,
        });
        self.settle_at = Some(Instant::now() + REST);
        self.call("Page.startScreencast", start).await.is_some()
    }

    /// Follows the line of whoever looks. Chrome keeps the quality of a screencast until it is started again. The
    /// frames before and after that answer the same look, so nothing waits here.
    async fn suit_line(&mut self, tab: &TabNow) -> bool {
        let is_crowded = Arc::strong_count(&self.line) == 1;
        let now = Instant::now();
        if is_crowded == self.is_low || now < self.quality_until || tab.is_loading || tab.has_dialog
        {
            return true;
        }
        self.is_low = is_crowded;
        self.quality_until = now + QUALITY_STAYS;
        self.acks.clear();
        // Nobody knows whether a screencast that did not stop still runs: its viewers poll then.
        if self.call("Page.stopScreencast", json!({})).await.is_none() {
            return false;
        }
        if self.start().await {
            return true;
        }
        self.is_low = !self.is_low;
        self.start().await
    }

    fn acknowledge(&mut self) {
        if let Some((_, number)) = self.acks.pop_front() {
            let browser = self.browser.clone();
            let target = self.target();
            let external = self.external_tab_id.is_some();
            tokio::spawn(async move {
                let (browser, until) = (browser.upgrade()?, Instant::now() + CALL_BUDGET);
                let params = json!({"sessionId": number});
                let ack = "Page.screencastFrameAck";
                let sent = if external {
                    watching(browser.call_target(&target, ack, params, until)).await
                } else {
                    browser.call_target(&target, ack, params, until).await
                };
                sent.ok()
            });
        }
    }

    async fn event(&mut self, event: Option<Value>) -> bool {
        match event {
            Some(params) => self.frame(params).await,
            None => false,
        }
    }

    async fn frame(&mut self, mut params: Value) -> bool {
        let Some(tab) = self.now() else {
            return false;
        };
        let edge = |key: &str| params["metadata"][key].as_f64().unwrap_or(0.0).round() as u32;
        let size = (edge("deviceWidth"), edge("deviceHeight"));
        let drawn_at =
            (params["metadata"]["timestamp"].as_f64().unwrap_or(0.0) * 1_000_000.0) as u64;
        let number = params["sessionId"].as_i64().unwrap_or(0);
        let Value::String(data) = params["data"].take() else {
            return true;
        };
        let now = Instant::now();
        self.acks.push_back((now + ACK_DELAY, number));
        if drawn_at < self.drawn_since {
            // Older than what was asked for or shown. A clock that was set back ends the cast.
            return now_micros() + DISPLAY_LEAD.as_micros() as u64 >= self.drawn_since;
        }
        self.drawn_since = drawn_at;
        let effective_size = if self.external_tab_id.is_some() {
            if size.0 == 0 || size.1 == 0 {
                return true;
            }
            self.last_size = Some(size);
            size
        } else {
            if size != tab.size {
                // Chrome on macOS can draw a new page in the size of its window. Taking a picture sets that right.
                let since = *self.stray_since.get_or_insert(now);
                self.settle_at.get_or_insert(now + REST);
                return now.duration_since(since) <= STRAYS_LAST;
            }
            tab.size
        };
        self.stray_since = None;
        // A capture makes Chrome send the page once more: the sharp picture stays then.
        if data == self.last {
            return true;
        }
        if self.acks.len() > 1 {
            self.patience = REST;
        }
        self.settle_at = Some(now + self.patience);
        self.last.clone_from(&data);
        self.show(data, ImageFormat::Jpeg, &tab, effective_size, drawn_at)
            .await;
        self.suit_line(&tab).await
    }

    /// Takes the resting page as it is, sharper than a moving picture and with what Chrome dropped of it.
    async fn settle(&mut self) -> bool {
        self.settle_at = None;
        let Some(tab) = self.now() else {
            return false;
        };
        // The capture gives the page the size it began with again: never while a call may change that.
        let quiet = tab.op_lock.try_lock().ok().filter(|_| !tab.has_dialog);
        let Some(quiet) = quiet else {
            self.settle_at = Some(Instant::now() + REST);
            return true;
        };
        self.patience = (self.patience * 2).min(MOST_REST);
        let taken_at = now_micros();
        let shot = json!({
            "format": "webp", "quality": WEBP_QUALITY, "captureBeyondViewport": false, "fromSurface": true,
        });
        let shot = self.call("Page.captureScreenshot", shot).await;
        drop(quiet);
        while let Ok(event) = self.events.try_recv() {
            if !self.event(event).await {
                return false;
            }
        }
        let Some(tab) = self.now() else {
            return false;
        };
        // Else something newer came meanwhile, and rests later.
        if self.settle_at.is_none()
            && let Some(Value::String(data)) = shot.map(|mut shot| shot["data"].take())
        {
            let size = if self.external_tab_id.is_some() {
                self.last_size.unwrap_or(tab.size)
            } else {
                tab.size
            };
            self.show(data, ImageFormat::WebP, &tab, size, taken_at)
                .await;
        }
        true
    }

    async fn show(
        &self,
        base64: String,
        format: ImageFormat,
        tab: &TabNow,
        size: (u32, u32),
        drawn_at: u64,
    ) {
        let width = self.width;
        let Some(image) = fitted(base64, format, size, width).await else {
            return;
        };
        self.shown.send_replace(Some(Arc::new(CastPicture {
            id: NEXT_PICTURE.fetch_add(1, Ordering::Relaxed),
            look: self.look,
            held: tab.held || drawn_at <= tab.held_until,
            image,
            viewport: size,
            captured_at: drawn_at / 1_000,
        })));
    }
}

/// The picture as Chrome made it when it is within the limits of a live frame, else made smaller as a JPEG. None
/// for a picture that has not the shape of the page. Nothing here writes a WebP: only Chrome makes a lossy one.
pub(crate) async fn fitted(
    base64: String,
    format: ImageFormat,
    size: (u32, u32),
    max_width: u32,
) -> Option<CastImage> {
    let encoded = STANDARD.decode(&base64).ok()?;
    let reader = image::ImageReader::with_format(std::io::Cursor::new(&encoded), format);
    let (width, height) = reader.into_dimensions().ok()?;
    let skew = (f64::from(width) * f64::from(size.1)) - (f64::from(height) * f64::from(size.0));
    if width == 0 || height == 0 || skew.abs() > 2.0 * f64::from(size.0.max(size.1)) {
        return None;
    }
    if width <= max_width && height <= MAX_HEIGHT && encoded.len() <= LIVE_FRAME_MAX_BYTES {
        let mime = match format {
            ImageFormat::WebP => PreviewFrameMime::ImageWebp,
            _ => PreviewFrameMime::ImageJpeg,
        };
        return Some(CastImage {
            mime,
            base64,
            width,
            height,
        });
    }
    let quality = match format {
        ImageFormat::WebP => REST_JPEG_QUALITY,
        _ => JPEG_QUALITY,
    };
    let smaller = move || {
        let picture = crate::screen::bounded_image::decode_as(&encoded, format).ok()?;
        let (css, width) = (u64::from(size.0), u64::from(max_width));
        encode_live_jpeg_with_cap(&picture, css, width, quality, 3.0, LIVE_FRAME_MAX_BYTES)
    };
    let frame = tokio::task::spawn_blocking(smaller).await.ok()??;
    Some(CastImage {
        mime: PreviewFrameMime::ImageJpeg,
        base64: STANDARD.encode(&frame.jpeg),
        width: frame.width,
        height: frame.height,
    })
}

/// The time as Chrome's frames tell it, in microseconds.
pub(crate) fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64)
}
