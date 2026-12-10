//! Which screenshots a finished cell's live result carries.
//!
//! Only a completed cell carries images. The ones it names (an imageRef anywhere in the value it
//! returned, or passed to `screen.emitImage`) are attached in capture order. A completed cell that
//! names none still gets its latest capture, so a screenshot is not dropped because the cell
//! returned something else, unless the cell filled a secret, login, card or one-time code. A
//! failed, stopped or timed-out cell carries none, even when its frame holds a value.

use crate::screen::app_port::AppImage;
use goat2_contracts::ScreenRunStatus;
use serde_json::Value;
use std::collections::BTreeSet;

/// The images to attach; everything else held for the cell is dropped by the caller.
pub fn attached_images(
    status: &ScreenRunStatus,
    returned: Option<&Value>,
    emitted: Option<&Value>,
    held: Vec<AppImage>,
    secret_fill: bool,
) -> Vec<AppImage> {
    if *status != ScreenRunStatus::Completed || held.is_empty() {
        return Vec::new();
    }
    let mut named = BTreeSet::new();
    collect_strings(returned.unwrap_or(&Value::Null), &mut named);
    collect_strings(emitted.unwrap_or(&Value::Null), &mut named);
    if held
        .iter()
        .any(|image| named.contains(image.image_ref.as_str()))
    {
        return held
            .into_iter()
            .filter(|image| named.contains(image.image_ref.as_str()))
            .collect();
    }
    if secret_fill {
        return Vec::new();
    }
    held.into_iter().last().into_iter().collect()
}

/// Every string anywhere in a JSON value (keys excluded).
fn collect_strings<'a>(value: &'a Value, out: &mut BTreeSet<&'a str>) {
    match value {
        Value::String(text) => {
            out.insert(text);
        }
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn image(r: &str) -> AppImage {
        AppImage {
            image_ref: r.into(),
            mime_type: "image/png",
            bytes: vec![1, 2, 3],
        }
    }
    fn held() -> Vec<AppImage> {
        vec![image("a"), image("b"), image("c")]
    }
    fn refs(images: &[AppImage]) -> Vec<&str> {
        images.iter().map(|i| i.image_ref.as_str()).collect()
    }

    #[test]
    fn named_images_win_and_keep_capture_order() {
        let returned = json!({"shot": {"imageRef": "c"}, "other": ["a"]});
        let got = attached_images(
            &ScreenRunStatus::Completed,
            Some(&returned),
            None,
            held(),
            false,
        );
        assert_eq!(refs(&got), ["a", "c"]);
    }

    #[test]
    fn emitted_refs_attach_beside_the_returned_ones() {
        let returned = json!({"shot": {"imageRef": "a"}});
        let emitted = json!(["b", "not-captured"]);
        let got = attached_images(
            &ScreenRunStatus::Completed,
            Some(&returned),
            Some(&emitted),
            held(),
            false,
        );
        assert_eq!(refs(&got), ["a", "b"]);
    }

    #[test]
    fn a_completed_cell_naming_none_gets_its_latest_capture() {
        let returned = json!({"title": "Example", "list": ["x"]});
        let got = attached_images(
            &ScreenRunStatus::Completed,
            Some(&returned),
            None,
            held(),
            false,
        );
        assert_eq!(refs(&got), ["c"]);
        let got = attached_images(&ScreenRunStatus::Completed, None, None, held(), false);
        assert_eq!(refs(&got), ["c"]);
        let forged = json!(["zzz"]);
        let got = attached_images(
            &ScreenRunStatus::Completed,
            None,
            Some(&forged),
            held(),
            false,
        );
        assert_eq!(
            refs(&got),
            ["c"],
            "an emitted ref that names no capture is ignored"
        );
    }

    #[test]
    fn failed_stopped_and_secret_cells_stay_closed() {
        let returned = json!({"shot": {"imageRef": "a"}});
        for status in [
            ScreenRunStatus::Failed,
            ScreenRunStatus::Stopped,
            ScreenRunStatus::Deadline,
            ScreenRunStatus::ResourceExhausted,
        ] {
            assert!(
                attached_images(&status, Some(&returned), Some(&json!(["b"])), held(), false)
                    .is_empty(),
                "{status:?} carries no images"
            );
            assert!(attached_images(&status, None, None, held(), false).is_empty());
        }
        assert!(
            attached_images(
                &ScreenRunStatus::Completed,
                Some(&json!(1)),
                None,
                held(),
                true
            )
            .is_empty(),
            "a cell that filled a secret gets no automatic image"
        );
        let got = attached_images(
            &ScreenRunStatus::Completed,
            Some(&returned),
            None,
            held(),
            true,
        );
        assert_eq!(refs(&got), ["a"], "an image it named itself still attaches");
        assert!(
            attached_images(&ScreenRunStatus::Completed, None, None, Vec::new(), false).is_empty()
        );
    }
}
