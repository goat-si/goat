//! Images in what Aside sends during a Remote Control turn.
//!
//! A block holds its image inline or names it ("media/..."). A named one is asked for on the turn's own
//! socket, and its tool call is reported once every image arrived, failed or took too long. All other
//! frames go on meanwhile.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::tool_media::{is_plain_name, raster_mime};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::media::{Image, ImageBudget, MAX_IMAGES, tool_content};

/// Longest wait for a named image. It starts again with each one that arrives, since they share a socket.
pub(crate) const MEDIA_WAIT: Duration = Duration::from_secs(10);

const MAX_REF_BYTES: usize = 512;
/// Most tool calls held back for a named image. Later ones are reported without theirs.
const MAX_HELD: usize = 8;

pub(crate) struct TurnMedia {
    updates: mpsc::UnboundedSender<Value>,
    wait: Duration,
    /// Named images asked for, and when to give up on each.
    waiting: HashMap<String, Instant>,
    asked: usize,
    fetched: ImageBudget,
    /// Tool calls with an image still on its way.
    held: Vec<Report>,
    /// The named images that arrived, within the budget above.
    arrived: HashMap<String, Arc<Image>>,
    /// Hashes of the names and bytes of images in reported tool calls.
    shown: HashSet<u64>,
}

/// A tool call to be reported with its images.
#[derive(Default)]
struct Report {
    tool_call_id: String,
    failed: bool,
    /// Made for images alone: without one it failed.
    images_only: bool,
    text: String,
    images: Vec<Slot>,
    budget: ImageBudget,
    /// Images left out.
    missing: usize,
}

/// An image of a tool call, by its name, its bytes or both. Without bytes it is still on its way.
struct Slot {
    name: Option<String>,
    image: Option<Arc<Image>>,
}

impl Slot {
    fn keys(&self) -> impl Iterator<Item = u64> {
        let name = self.name.as_ref().map(|name| hash(name.as_bytes()));
        let bytes = self.image.as_ref().map(|image| hash(&image.bytes));
        name.into_iter().chain(bytes)
    }
}

impl TurnMedia {
    pub(crate) fn new(updates: mpsc::UnboundedSender<Value>, wait: Duration) -> Self {
        Self {
            updates,
            wait,
            waiting: HashMap::new(),
            asked: 0,
            fetched: ImageBudget::default(),
            held: Vec::new(),
            arrived: HashMap::new(),
            shown: HashSet::new(),
        }
    }

    /// Reports the result of a tool call. The names returned are to be asked for.
    pub(crate) fn tool_result(
        &mut self,
        id: &str,
        failed: bool,
        text: String,
        message: &Value,
    ) -> Vec<String> {
        // GOAT keeps the first final update of a tool call, so the older of two is dropped here.
        self.held.retain(|report| report.tool_call_id != id);
        let mut requests = Vec::new();
        let mut report = Report {
            tool_call_id: id.to_owned(),
            failed,
            text,
            ..Report::default()
        };
        for block in image_blocks(message) {
            self.add(&mut report, block, false, &mut requests);
        }
        self.report(report);
        requests
    }

    /// Shows the images of a reply that no tool call showed, as a tool call of their own.
    pub(crate) fn assistant_message(&mut self, message: &Value) -> Vec<String> {
        let mut requests = Vec::new();
        let mut report = Report {
            tool_call_id: format!("aside-image-{}", uuid::Uuid::new_v4().simple()),
            images_only: true,
            ..Report::default()
        };
        for block in image_blocks(message) {
            self.add(&mut report, block, true, &mut requests);
        }
        if report.images.is_empty() && report.missing == 0 {
            return requests;
        }
        let _ = self.updates.send(json!({
            "sessionUpdate": "tool_call",
            "toolCallId": report.tool_call_id,
            "title": "Image",
            "kind": "other",
            "status": "in_progress"
        }));
        self.report(report);
        requests
    }

    /// Takes in a media frame: the image asked for, or none when it is gone.
    pub(crate) fn reply(&mut self, frame: &Value) {
        let Some(name) = frame.get("ref").and_then(Value::as_str) else {
            return;
        };
        if self.waiting.remove(name).is_none() {
            return;
        }
        let image = Image::from_base64(frame.get("data").and_then(Value::as_str))
            .and_then(|image| self.fetched.admit(image.bytes.len()).map(|()| image))
            .ok()
            .map(Arc::new);
        self.settle(name, image.as_ref());
        if let Some(image) = image {
            self.arrived.insert(name.to_owned(), image);
        }
        let deadline = Instant::now() + self.wait;
        self.waiting.values_mut().for_each(|at| *at = deadline);
        self.report_complete();
    }

    /// Returns when the wait for some image is over. Never without one.
    pub(crate) async fn overdue(&self) {
        match self.waiting.values().min() {
            Some(at) => tokio::time::sleep_until(*at).await,
            None => std::future::pending().await,
        }
    }

    pub(crate) fn give_up_overdue(&mut self) {
        let now = Instant::now();
        self.give_up(|at| at <= now);
    }

    /// Reports everything now, without the images still on their way.
    pub(crate) fn flush(&mut self) {
        self.give_up(|_| true);
    }

    /// Whether every tool call is reported.
    pub(crate) fn is_idle(&self) -> bool {
        self.held.is_empty()
    }

    fn give_up(&mut self, over: impl Fn(Instant) -> bool) {
        let names: Vec<String> = self
            .waiting
            .iter()
            .filter(|(_, at)| over(**at))
            .map(|(name, _)| name.clone())
            .collect();
        for name in names {
            self.waiting.remove(&name);
            self.settle(&name, None);
        }
        self.report_complete();
    }

    /// Adds the image of a block to a report. With only_new, one already in a tool call is passed over.
    fn add(
        &mut self,
        report: &mut Report,
        block: &Value,
        only_new: bool,
        requests: &mut Vec<String>,
    ) {
        let Some(name) = named(block) else {
            match report.budget.take(block) {
                Ok(image) => {
                    if !(only_new && self.is_known(report, hash(&image.bytes))) {
                        report.images.push(Slot {
                            name: None,
                            image: Some(Arc::new(image)),
                        });
                    }
                }
                Err(_) => report.missing += 1,
            }
            return;
        };
        if only_new && self.is_known(report, hash(name.as_bytes())) {
            return;
        }
        let mime = block.get("mimeType").and_then(Value::as_str);
        let usable = is_media_name(name)
            && mime.is_none_or(|mime| raster_mime(mime).is_some())
            && report.images.len() < MAX_IMAGES;
        let arrived = self.arrived.get(name).cloned();
        let shown = usable
            && match &arrived {
                Some(image) => report.budget.admit(image.bytes.len()).is_ok(),
                None => self.held.len() < MAX_HELD && self.ask(name, requests),
            };
        if shown {
            report.images.push(Slot {
                name: Some(name.to_owned()),
                image: arrived,
            });
        } else {
            report.missing += 1;
        }
    }

    fn is_known(&self, report: &Report, key: u64) -> bool {
        self.shown.contains(&key)
            || self
                .held
                .iter()
                .chain([report])
                .flat_map(|report| &report.images)
                .any(|slot| slot.keys().any(|known| known == key))
    }

    /// Whether the named image is on its way, asked for now if need be.
    fn ask(&mut self, name: &str, requests: &mut Vec<String>) -> bool {
        if self.waiting.contains_key(name) {
            return true;
        }
        if self.asked >= MAX_IMAGES {
            return false;
        }
        self.asked += 1;
        let deadline = Instant::now() + self.wait;
        self.waiting.insert(name.to_owned(), deadline);
        requests.push(name.to_owned());
        true
    }

    fn settle(&mut self, name: &str, image: Option<&Arc<Image>>) {
        for report in &mut self.held {
            let Report {
                images,
                budget,
                missing,
                ..
            } = report;
            images.retain_mut(|slot| {
                if slot.image.is_some() || slot.name.as_deref() != Some(name) {
                    return true;
                }
                slot.image = image
                    .filter(|image| budget.admit(image.bytes.len()).is_ok())
                    .cloned();
                *missing += usize::from(slot.image.is_none());
                slot.image.is_some()
            });
        }
    }

    fn report(&mut self, report: Report) {
        self.held.push(report);
        self.report_complete();
    }

    fn report_complete(&mut self) {
        let (held, complete) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(Report::is_waiting);
        self.held = held;
        for report in complete {
            self.shown.extend(report.images.iter().flat_map(Slot::keys));
            let _ = self.updates.send(report.update());
        }
    }
}

impl Report {
    fn is_waiting(&self) -> bool {
        let mut images = self.images.iter();
        images.any(|slot| slot.image.is_none())
    }

    fn update(self) -> Value {
        let images: Vec<Arc<Image>> = self
            .images
            .into_iter()
            .filter_map(|slot| slot.image)
            .collect();
        let mut text = self.text;
        if self.missing > 0 {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!(
                "[{} of the images could not be shown]",
                self.missing
            ));
        }
        let failed = self.failed || (self.images_only && images.is_empty());
        let status = if failed { "failed" } else { "completed" };
        tool_update(&self.tool_call_id, status, &text, &images)
    }
}

/// The update of a tool call that is still running: its text and the images already in it.
pub(crate) fn running_update(id: &str, text: &str, value: &Value) -> Option<Value> {
    let mut budget = ImageBudget::default();
    let images: Vec<Arc<Image>> = image_blocks(value)
        .filter_map(|block| budget.take(block).ok())
        .map(Arc::new)
        .collect();
    (!text.is_empty() || !images.is_empty()).then(|| tool_update(id, "in_progress", text, &images))
}

fn tool_update(id: &str, status: &str, text: &str, images: &[Arc<Image>]) -> Value {
    let mut update = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "status": status,
        "content": tool_content(text, images)
    });
    // GOAT draws images only in rows of this kind; a command or web search row would drop them
    // (goat2-engine-acp items/projector/mod.rs write_tool).
    if !images.is_empty() {
        update["kind"] = json!("other");
    }
    update
}

fn image_blocks(message: &Value) -> impl Iterator<Item = &Value> {
    let blocks = message.get("content").and_then(Value::as_array);
    blocks
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("image"))
}

/// The name of an image that is not inline.
fn named(block: &Value) -> Option<&str> {
    let inline = block.get("data").and_then(Value::as_str);
    if inline.is_some_and(|data| !data.trim().is_empty()) {
        return None;
    }
    block.get("ref").and_then(Value::as_str)
}

fn is_media_name(name: &str) -> bool {
    name.len() <= MAX_REF_BYTES
        && name
            .strip_prefix("media/")
            .is_some_and(|below| below.split('/').all(is_plain_name))
}

fn hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(names: &[String]) -> Value {
        let blocks: Vec<Value> = names
            .iter()
            .map(|name| json!({ "type": "image", "ref": name, "mimeType": "image/png" }))
            .collect();
        json!({ "content": blocks })
    }

    fn images(update: &Value) -> usize {
        let content = update["content"].as_array().expect("content");
        content
            .iter()
            .filter(|entry| entry["content"]["type"] == "image")
            .count()
    }

    #[tokio::test(start_paused = true)]
    async fn an_image_that_never_arrives_ends_its_wait_and_others_are_kept() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut media = TurnMedia::new(tx, MEDIA_WAIT);
        let names = ["media/a.png".to_owned(), "media/b.png".to_owned()];
        assert_eq!(
            media.tool_result("t", false, "text".to_owned(), &result(&names)),
            names
        );
        let mut frame = Image::from_bytes(b"\x89PNG\r\n\x1a\nx".to_vec())
            .expect("image")
            .block();
        frame["ref"] = json!("media/b.png");
        media.reply(&frame);
        assert!(rx.try_recv().is_err(), "the first image is still awaited");

        let started = Instant::now();
        media.overdue().await;
        assert_eq!(started.elapsed(), MEDIA_WAIT);
        media.give_up_overdue();
        assert!(media.is_idle());
        let update = rx.try_recv().expect("reported");
        assert_eq!(
            (images(&update), &update["status"]),
            (1, &json!("completed"))
        );
        // A late reply changes nothing.
        frame["ref"] = json!("media/a.png");
        media.reply(&frame);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_turn_asks_for_at_most_eight_named_images() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut media = TurnMedia::new(tx, MEDIA_WAIT);
        let names: Vec<String> = (0..12).map(|n| format!("media/{n}.png")).collect();
        let first = media.tool_result("a", false, String::new(), &result(&names[..6]));
        let second = media.tool_result("b", false, String::new(), &result(&names[6..]));
        assert_eq!((first.len(), second.len()), (6, 2));
    }

    #[test]
    fn a_result_sent_again_replaces_the_one_still_waiting() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut media = TurnMedia::new(tx, MEDIA_WAIT);
        let names = ["media/a.png".to_owned()];
        media.tool_result("t", false, "first".to_owned(), &result(&names));
        media.tool_result("t", false, "second".to_owned(), &result(&[]));
        media.flush();
        let update = rx.try_recv().expect("reported");
        assert_eq!(update["content"][0]["content"]["text"], "second");
        assert!(
            rx.try_recv().is_err(),
            "GOAT keeps the first final update only"
        );
    }

    #[test]
    fn an_image_of_a_replaced_result_is_still_shown_by_a_later_reply() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut media = TurnMedia::new(tx, MEDIA_WAIT);
        let names = ["media/a.png".to_owned()];
        let first = media.tool_result("t", false, String::new(), &result(&names));
        assert_eq!(first, names);
        media.tool_result("t", false, "second".to_owned(), &result(&[]));
        assert!(media.is_idle(), "nothing shown waits for the image");
        let mut frame = Image::from_bytes(b"\x89PNG\r\n\x1a\nx".to_vec())
            .expect("image")
            .block();
        frame["ref"] = json!("media/a.png");
        media.reply(&frame);
        let again = media.assistant_message(&result(&names));
        assert!(again.is_empty(), "it is here already");
        let last = std::iter::from_fn(|| rx.try_recv().ok()).last();
        assert_eq!(images(&last.expect("shown")), 1);
        assert!(media.assistant_message(&result(&names)).is_empty());
        assert!(rx.try_recv().is_err(), "shown once");
    }

    #[test]
    fn results_that_name_one_image_again_and_again_are_not_all_held() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut media = TurnMedia::new(tx, MEDIA_WAIT);
        let names = vec!["media/a.png".to_owned(); 100];
        for id in 0..100 {
            media.tool_result(&id.to_string(), false, String::new(), &result(&names));
        }
        let mut frame = Image::from_bytes(b"\x89PNG\r\n\x1a\nx".to_vec())
            .expect("image")
            .block();
        frame["ref"] = json!("media/a.png");
        media.reply(&frame);
        let shown: Vec<usize> = std::iter::from_fn(|| rx.try_recv().ok())
            .map(|update| images(&update))
            .collect();
        assert_eq!(shown.len(), 100, "each result is reported");
        assert_eq!(shown.iter().max(), Some(&MAX_IMAGES));
        assert_eq!(shown.iter().filter(|count| **count > 0).count(), 8);
    }

    #[test]
    fn only_plain_names_below_media_are_asked_for() {
        for name in ["media/a.png", "media/ab/cd-1.webp"] {
            assert!(is_media_name(name), "{name}");
        }
        for name in [
            "media/",
            "media/../a",
            "media//a",
            "media/a/..",
            "media/%2e%2e/a",
            "media/a\\b",
            "/media/a",
            "other/a",
            "https://x/media/a",
        ] {
            assert!(!is_media_name(name), "{name}");
        }
    }
}
