//! Images in what Aside sends during a Remote Control turn.
//!
//! A block holds its image inline or names it ("media/..."). A named one is asked for on the turn's own
//! socket, and its tool call is reported once every image arrived, failed or took too long. All other
//! frames go on meanwhile.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use goat2_engine_api::tool_media::{is_plain_name, raster_mime};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::media::{Image, ImageBudget, MAX_IMAGES, tool_content};

/// Longest wait for a named image. It starts again with each one that arrives, since they share a socket.
pub(crate) const MEDIA_WAIT: Duration = Duration::from_secs(10);

const MAX_REF_BYTES: usize = 512;

pub(crate) struct TurnMedia {
    updates: mpsc::UnboundedSender<Value>,
    wait: Duration,
    /// Named images asked for, and when to give up on each.
    waiting: HashMap<String, Instant>,
    asked: usize,
    fetched: ImageBudget,
    reports: Vec<Report>,
    /// Hashes of the names and bytes of images already in a tool call.
    seen: HashSet<u64>,
}

/// A tool call to be reported with its images.
struct Report {
    tool_call_id: String,
    failed: bool,
    /// Made for images alone: without one it failed.
    images_only: bool,
    text: String,
    images: Vec<Slot>,
}

enum Slot {
    Ready(Image),
    Waiting(String),
    Missing,
}

impl TurnMedia {
    pub(crate) fn new(updates: mpsc::UnboundedSender<Value>, wait: Duration) -> Self {
        Self {
            updates,
            wait,
            waiting: HashMap::new(),
            asked: 0,
            fetched: ImageBudget::default(),
            reports: Vec::new(),
            seen: HashSet::new(),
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
        let mut requests = Vec::new();
        let images = image_blocks(message)
            .map(|block| self.slot(block, &mut requests))
            .collect();
        self.reports.push(Report {
            tool_call_id: id.to_owned(),
            failed,
            images_only: false,
            text,
            images,
        });
        self.report_complete();
        requests
    }

    /// Shows the images of a reply that no tool call showed, as a tool call of their own.
    pub(crate) fn assistant_message(&mut self, message: &Value) -> Vec<String> {
        let mut requests = Vec::new();
        let mut images = Vec::new();
        for block in image_blocks(message) {
            let known = match named(block) {
                Some(name) => self.seen.contains(&hash(name.as_bytes())),
                None => Image::from_block(block)
                    .is_ok_and(|image| self.seen.contains(&hash(&image.bytes))),
            };
            if !known {
                images.push(self.slot(block, &mut requests));
            }
        }
        if images.is_empty() {
            return requests;
        }
        let id = format!("aside-image-{}", uuid::Uuid::new_v4().simple());
        let _ = self.updates.send(json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": "Image",
            "kind": "other",
            "status": "in_progress"
        }));
        self.reports.push(Report {
            tool_call_id: id,
            failed: false,
            images_only: true,
            text: String::new(),
            images,
        });
        self.report_complete();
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
            .ok();
        if let Some(image) = &image {
            self.seen.insert(hash(&image.bytes));
        }
        self.settle(name, image);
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

    pub(crate) fn is_idle(&self) -> bool {
        self.waiting.is_empty()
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

    fn slot(&mut self, block: &Value, requests: &mut Vec<String>) -> Slot {
        let Some(name) = named(block) else {
            return match Image::from_block(block) {
                Ok(image) => {
                    self.seen.insert(hash(&image.bytes));
                    Slot::Ready(image)
                }
                Err(_) => Slot::Missing,
            };
        };
        let mime = block.get("mimeType").and_then(Value::as_str);
        if !is_media_name(name) || mime.is_some_and(|mime| raster_mime(mime).is_none()) {
            return Slot::Missing;
        }
        if !self.waiting.contains_key(name) {
            if self.asked >= MAX_IMAGES {
                return Slot::Missing;
            }
            self.asked += 1;
            self.waiting
                .insert(name.to_owned(), Instant::now() + self.wait);
            requests.push(name.to_owned());
        }
        self.seen.insert(hash(name.as_bytes()));
        Slot::Waiting(name.to_owned())
    }

    fn settle(&mut self, name: &str, image: Option<Image>) {
        for slot in self
            .reports
            .iter_mut()
            .flat_map(|report| &mut report.images)
        {
            if matches!(slot, Slot::Waiting(waiting) if waiting == name) {
                *slot = image.clone().map_or(Slot::Missing, Slot::Ready);
            }
        }
    }

    fn report_complete(&mut self) {
        let is_waiting = |report: &Report| {
            let mut slots = report.images.iter();
            slots.any(|slot| matches!(slot, Slot::Waiting(_)))
        };
        let (waiting, complete) = std::mem::take(&mut self.reports)
            .into_iter()
            .partition(is_waiting);
        self.reports = waiting;
        for report in complete {
            let _ = self.updates.send(report.update());
        }
    }
}

impl Report {
    fn update(self) -> Value {
        let total = self.images.len();
        let images = self.images.into_iter().filter_map(|slot| match slot {
            Slot::Ready(image) => Some(image),
            Slot::Waiting(_) | Slot::Missing => None,
        });
        let images = within_budget(images);
        let mut text = self.text;
        note_missing(&mut text, total - images.len());
        let failed = self.failed || (self.images_only && images.is_empty());
        tool_update(
            &self.tool_call_id,
            if failed { "failed" } else { "completed" },
            &text,
            &images,
        )
    }
}

/// The update of a tool call that is still running: its text and the images already in it.
pub(crate) fn running_update(id: &str, text: &str, value: &Value) -> Option<Value> {
    let images =
        within_budget(image_blocks(value).filter_map(|block| Image::from_block(block).ok()));
    (!text.is_empty() || !images.is_empty()).then(|| tool_update(id, "in_progress", text, &images))
}

fn tool_update(id: &str, status: &str, text: &str, images: &[Image]) -> Value {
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

fn within_budget(images: impl Iterator<Item = Image>) -> Vec<Image> {
    let mut budget = ImageBudget::default();
    images
        .filter(|image| budget.admit(image.bytes.len()).is_ok())
        .collect()
}

fn note_missing(text: &mut String, missing: usize) {
    if missing > 0 {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("[{missing} of the images could not be shown]"));
    }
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
