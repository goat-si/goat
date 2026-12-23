//! Leaving out a screenshot the agent already has.
//!
//! A picture counts as seen once a finished cell of this turn attached it. With `dedupe: true`, a
//! capture with the same pixels is answered by its hash alone and its bytes are dropped. Its points
//! still work: the picture the agent has shows the same pixels.

use super::*;
use crate::screen::app_port::AppImage;

/// The screenshot in a call's answer: the answer itself, or the image of an observation.
fn shot_in(value: &mut Value) -> Option<&mut serde_json::Map<String, Value>> {
    let own = value.get("imageRef").is_some_and(Value::is_string);
    let shot = if own { value } else { value.get_mut("image")? };
    shot.as_object_mut()
        .filter(|shot| shot.contains_key("imageRef"))
}

pub(super) fn wants_dedupe(args: Option<&Value>) -> bool {
    let first = args.and_then(|a| a.get(0));
    first.is_some_and(|a| {
        a.get("dedupe") == Some(&Value::Bool(true))
            || a.get("shot").and_then(|s| s.get("dedupe")) == Some(&Value::Bool(true))
    })
}

impl Bindings {
    /// Remembers a new capture's hash, and for `dedupe` takes its picture back when the agent has it.
    pub(super) fn settle_shot(
        &mut self,
        value: &mut Value,
        held: &mut Vec<AppImage>,
        dedupe: bool,
    ) {
        let Some(shot) = shot_in(value) else {
            return;
        };
        let text = |key: &str| shot.get(key).and_then(Value::as_str).map(str::to_owned);
        let (Some(image_ref), Some(hash)) = (text("imageRef"), text("hash")) else {
            return;
        };
        // A picture this cell already holds, asked for without dedupe, stays.
        let held_before = self.shot_hashes.contains_key(&image_ref);
        if dedupe && !held_before && self.shown_shots.contains(&hash) {
            held.retain(|image| image.image_ref != image_ref);
            shot.remove("imageRef");
            shot.insert(
                "unchanged".into(),
                json!(format!("unchanged (hash={hash})")),
            );
            return;
        }
        self.shot_hashes.insert(image_ref, hash);
    }

    /// Records the pictures a finished cell attached.
    pub(in crate::screen) fn note_attached<'a>(&mut self, refs: impl Iterator<Item = &'a str>) {
        for image_ref in refs {
            if let Some(hash) = self.shot_hashes.get(image_ref) {
                self.shown_shots.insert(hash.clone());
            }
        }
        self.shot_hashes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(image_ref: &str, hash: &str) -> (Value, AppImage) {
        (
            json!({"imageRef": image_ref, "hash": hash, "regionId": "r"}),
            AppImage {
                image_ref: image_ref.into(),
                mime_type: "image/png",
                bytes: vec![1],
            },
        )
    }

    #[test]
    fn only_a_picture_the_agent_received_is_left_out() {
        let mut table = Bindings::default();
        let mut held = Vec::new();
        let take = |table: &mut Bindings, held: &mut Vec<AppImage>, name: &str, hash: &str| {
            let (mut value, image) = capture(name, hash);
            held.push(image);
            table.settle_shot(&mut value, held, true);
            value
        };
        // Taken twice but never attached: both are pictures.
        assert!(
            take(&mut table, &mut held, "a", "h1")
                .get("unchanged")
                .is_none()
        );
        table.note_attached([].into_iter());
        assert!(
            take(&mut table, &mut held, "b", "h1")
                .get("unchanged")
                .is_none()
        );
        table.note_attached(["b"].into_iter());
        held.clear();
        let same = take(&mut table, &mut held, "c", "h1");
        assert_eq!(same["unchanged"], "unchanged (hash=h1)");
        assert!(same.get("imageRef").is_none() && held.is_empty());
        assert_eq!(same["regionId"], "r");
        assert!(
            take(&mut table, &mut held, "d", "h2")
                .get("unchanged")
                .is_none()
        );
        // Without dedupe the same picture is sent again, also inside an observation.
        let (shot, image) = capture("e", "h1");
        held.push(image);
        let mut observation = json!({"text": "", "image": shot});
        table.settle_shot(&mut observation, &mut held, false);
        assert_eq!(observation["image"]["imageRef"], "e");
        table.note_attached([].into_iter());
        table.settle_shot(&mut observation, &mut held, true);
        assert!(observation["image"].get("imageRef").is_none());
    }

    #[test]
    fn dedupe_is_read_from_a_screenshot_or_an_observation() {
        assert!(wants_dedupe(Some(&json!([{"dedupe": true}]))));
        assert!(wants_dedupe(Some(&json!([{"shot": {"dedupe": true}}]))));
        assert!(!wants_dedupe(Some(&json!([{"dedupe": false}]))));
        assert!(!wants_dedupe(None));
    }
}
