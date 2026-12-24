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

/// Where a desktop app's pictures come from: its window, whichever target of the turn names it.
pub(super) fn app_source(binding: &crate::screen::app_port::AppBinding) -> String {
    format!("app:{}:{}", binding.pid, binding.window_id)
}

/// Where a phone's pictures come from.
pub(super) fn phone_source(binding: &crate::screen::phone_port::PhoneBinding) -> String {
    let host = binding.host.as_deref().unwrap_or("");
    format!("phone:{host}:{}", binding.device_id)
}

impl Bindings {
    /// Lets a `skipUnchanged` call refer only to a picture the agent has or this cell still holds: the
    /// newest one of that source. Without one the wish is dropped and a picture is sent, so a
    /// picture that was refused, left out of a result or lost with a failed cell is never named.
    pub(super) fn settle_skip_unchanged(
        &self,
        source: Option<&str>,
        args: &mut Value,
        held: &[AppImage],
    ) {
        let Some(args) = args.as_object_mut() else {
            return;
        };
        args.remove("unchangedFromImageRef");
        // Anything but true is the engine's to read or refuse.
        if args.get("skipUnchanged") != Some(&Value::Bool(true)) {
            return;
        }
        let known = source
            .and_then(|source| self.last_shots.get(source))
            .filter(|known| {
                self.attached_shots.contains(*known)
                    || held.iter().any(|image| image.image_ref == **known)
            });
        match known {
            Some(known) => {
                args.insert("unchangedFromImageRef".into(), json!(known));
            }
            None => {
                args.remove("skipUnchanged");
            }
        }
    }

    /// Remembers the picture a source just gave this cell, if the cell kept it.
    pub(super) fn note_last_shot(
        &mut self,
        source: Option<String>,
        image_ref: &str,
        held: &[AppImage],
    ) {
        if let Some(source) = source
            && held.iter().any(|image| image.image_ref == image_ref)
        {
            self.last_shots.insert(source, image_ref.to_owned());
        }
    }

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
            self.attached_shots.insert(image_ref.to_owned());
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

    #[test]
    fn skip_unchanged_may_name_only_a_picture_this_cell_holds_or_the_agent_got() {
        let mut table = Bindings::default();
        let asked = |table: &Bindings, source: &str, held: &[AppImage]| {
            let mut args = json!({"skipUnchanged": true, "unchangedFromImageRef": "forged"});
            table.settle_skip_unchanged(Some(source), &mut args, held);
            args
        };
        let named = |name: &str| json!({"skipUnchanged": true, "unchangedFromImageRef": name});
        assert_eq!(asked(&table, "w", &[]), json!({}));

        // Held by the running cell.
        let held = vec![capture("a", "h").1];
        table.note_last_shot(Some("w".into()), "a", &held);
        assert_eq!(asked(&table, "w", &held), named("a"));
        assert_eq!(asked(&table, "other", &held), json!({}));
        // The cell ended without attaching it: the agent never saw it.
        table.note_attached([].into_iter());
        assert_eq!(asked(&table, "w", &[]), json!({}));
        // Attached: later cells may refer to it.
        table.note_last_shot(Some("w".into()), "a", &held);
        table.note_attached(["a"].into_iter());
        assert_eq!(asked(&table, "w", &[]), named("a"));
        // A picture the cell did not keep changes nothing.
        table.note_last_shot(Some("w".into()), "b", &[]);
        assert_eq!(asked(&table, "w", &[]), named("a"));

        // The plain call and a wrong value go on as they are, without a forged reference.
        for skip in [json!(false), json!("yes")] {
            let mut args = json!({"skipUnchanged": skip, "unchangedFromImageRef": "forged"});
            table.settle_skip_unchanged(Some("w"), &mut args, &[]);
            assert_eq!(args, json!({"skipUnchanged": skip}));
        }
    }
}
