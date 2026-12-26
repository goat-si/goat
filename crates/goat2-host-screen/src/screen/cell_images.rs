//! Which screenshots a finished cell's live result carries.
//!
//! The ones a completed cell names (an imageRef anywhere in the value it
//! returned, or passed to `screen.emitImage`) are attached in capture order. A completed cell that
//! names none still gets its latest capture, so a screenshot is not dropped because the cell
//! returned something else, unless the cell filled a secret, login, card or one-time code. A
//! failed, stopped or timed-out cell carries all it had taken: each came back from a finished call, in
//! the form a completed cell would carry, and a later refusal says nothing about it. It carries none when
//! it filled a secret.
//!
//! Callers use [`select_attached_images`] so every dropped capture is explicitly accounted for
//! (`dropped_count`, `dropped_image_refs`, `dropped_reason`, and [`AttachedImagesReport::dropped_note`])
//! rather than silently discarded.

use crate::screen::app_port::AppImage;
use goat2_contracts::ScreenRunStatus;
use serde_json::Value;
use std::collections::BTreeSet;

/// Why one or more screenshots captured during a cell were omitted from the live tool result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DroppedImagesReason {
    /// Completed cell did not name any screenshot; only the latest capture was attached.
    OnlyLatestKept,
    /// Completed cell named specific screenshots; the remaining captures were omitted.
    OtherImagesNamed,
    /// Completed cell filled a secret/login/card/OTP and named no screenshots; all were omitted.
    SecretFillOmitted,
    /// Cell filled a secret/login/card/OTP and did not complete; all were omitted.
    CellIncomplete,
}

/// Result of selecting which captured screenshots attach to a finished cell's live result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedImagesReport {
    /// Images to attach as visible image blocks, in capture order.
    pub images: Vec<AppImage>,
    /// Total screenshots captured during the cell.
    pub captured_count: usize,
    /// Number of captured screenshots omitted from `images`.
    pub dropped_count: usize,
    /// `imageRef` identifiers of the omitted screenshots, in capture order (never raw image bytes).
    pub dropped_image_refs: Vec<String>,
    /// Reason screenshots were omitted, or `None` when every captured screenshot was attached.
    pub dropped_reason: Option<DroppedImagesReason>,
}

impl AttachedImagesReport {
    /// Human-readable, actionable note naming exact dropped and captured counts and how to keep
    /// multiple screenshots in one cell, or `None` when nothing was dropped.
    pub fn dropped_note(&self) -> Option<String> {
        let reason = self.dropped_reason?;
        if self.dropped_count == 0 {
            return None;
        }
        let noun = if self.dropped_count == 1 {
            "screenshot was"
        } else {
            "screenshots were"
        };
        let prefix = format!(
            "{} of {} captured {noun} dropped",
            self.dropped_count, self.captured_count
        );
        let detail = match reason {
            DroppedImagesReason::OnlyLatestKept => {
                "because a cell that does not name screenshots only attaches its latest capture. Pass each one to screen.emitImage(shot), or return the screenshot or observation object (or its `imageRef`) directly to receive visible image blocks — e.g. `const shot = await app.screenshot(); return { shot };` or `const obs = await phone.observe({ screenshot: true }); return { obs };` (`tab.observe({ screenshot: true })` works the same way)."
            }
            DroppedImagesReason::OtherImagesNamed => {
                "because the cell named other screenshots. Pass each one to screen.emitImage(shot), or return the screenshot or observation object (or its `imageRef`) directly to receive visible image blocks — e.g. `const shot = await app.screenshot(); return { shot };` or `const obs = await phone.observe({ screenshot: true }); return { obs };` (`tab.observe({ screenshot: true })` works the same way)."
            }
            DroppedImagesReason::SecretFillOmitted => {
                "because the cell filled a secret and did not explicitly name any screenshot. Pass non-sensitive captures to screen.emitImage(shot), or return the screenshot or observation object (or its `imageRef`) directly."
            }
            DroppedImagesReason::CellIncomplete => {
                "because the cell filled a secret and did not complete. Take the screenshot again in a new cell once the filled page has moved on."
            }
        };
        Some(format!("{prefix} {detail}"))
    }
}

/// Selects the images to attach and accounts for every dropped screenshot; anything not returned
/// in `report.images` is dropped by the caller.
pub fn select_attached_images(
    status: &ScreenRunStatus,
    returned: Option<&Value>,
    emitted: Option<&Value>,
    held: Vec<AppImage>,
    secret_fill: bool,
) -> AttachedImagesReport {
    let captured_count = held.len();
    if held.is_empty() {
        return AttachedImagesReport {
            images: Vec::new(),
            captured_count: 0,
            dropped_count: 0,
            dropped_image_refs: Vec::new(),
            dropped_reason: None,
        };
    }
    if *status != ScreenRunStatus::Completed && !secret_fill {
        return AttachedImagesReport {
            images: held,
            captured_count,
            dropped_count: 0,
            dropped_image_refs: Vec::new(),
            dropped_reason: None,
        };
    }
    if *status != ScreenRunStatus::Completed {
        let dropped_image_refs: Vec<String> = held.into_iter().map(|i| i.image_ref).collect();
        return AttachedImagesReport {
            images: Vec::new(),
            captured_count,
            dropped_count: captured_count,
            dropped_image_refs,
            dropped_reason: Some(DroppedImagesReason::CellIncomplete),
        };
    }

    let mut named = BTreeSet::new();
    collect_strings(returned.unwrap_or(&Value::Null), &mut named);
    collect_strings(emitted.unwrap_or(&Value::Null), &mut named);
    if held
        .iter()
        .any(|image| named.contains(image.image_ref.as_str()))
    {
        let mut kept = Vec::new();
        let mut dropped_image_refs = Vec::new();
        for image in held {
            if named.contains(image.image_ref.as_str()) {
                kept.push(image);
            } else {
                dropped_image_refs.push(image.image_ref);
            }
        }
        let dropped_count = dropped_image_refs.len();
        return AttachedImagesReport {
            images: kept,
            captured_count,
            dropped_count,
            dropped_image_refs,
            dropped_reason: (dropped_count > 0).then_some(DroppedImagesReason::OtherImagesNamed),
        };
    }

    if secret_fill {
        let dropped_image_refs: Vec<String> = held.into_iter().map(|i| i.image_ref).collect();
        return AttachedImagesReport {
            images: Vec::new(),
            captured_count,
            dropped_count: captured_count,
            dropped_image_refs,
            dropped_reason: Some(DroppedImagesReason::SecretFillOmitted),
        };
    }

    let mut kept = Vec::with_capacity(1);
    let mut dropped_image_refs = Vec::with_capacity(captured_count.saturating_sub(1));
    let last_idx = captured_count - 1;
    for (idx, image) in held.into_iter().enumerate() {
        if idx == last_idx {
            kept.push(image);
        } else {
            dropped_image_refs.push(image.image_ref);
        }
    }
    let dropped_count = dropped_image_refs.len();
    AttachedImagesReport {
        images: kept,
        captured_count,
        dropped_count,
        dropped_image_refs,
        dropped_reason: (dropped_count > 0).then_some(DroppedImagesReason::OnlyLatestKept),
    }
}

/// The images to attach; everything else held for the cell is dropped by the caller.
pub fn attached_images(
    status: &ScreenRunStatus,
    returned: Option<&Value>,
    emitted: Option<&Value>,
    held: Vec<AppImage>,
    secret_fill: bool,
) -> Vec<AppImage> {
    select_attached_images(status, returned, emitted, held, secret_fill).images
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
        let report = select_attached_images(
            &ScreenRunStatus::Completed,
            Some(&returned),
            None,
            held(),
            false,
        );
        assert_eq!(refs(&report.images), ["a", "c"]);
        assert_eq!(report.captured_count, 3);
        assert_eq!(report.dropped_count, 1);
        assert_eq!(report.dropped_image_refs, ["b"]);
        assert_eq!(
            report.dropped_reason,
            Some(DroppedImagesReason::OtherImagesNamed)
        );
        let note = report.dropped_note().expect("dropped note");
        assert!(note.contains("1 of 3 captured screenshot was dropped"));
        assert!(note.contains("screen.emitImage(shot)"));
    }

    #[test]
    fn every_observation_in_a_returned_array_keeps_its_picture() {
        let returned = json!([{"imageRef": "a", "elements": []}, [{"imageRef": "b"}], "c"]);
        let done = ScreenRunStatus::Completed;
        let got = attached_images(&done, Some(&returned), None, held(), false);
        assert_eq!(refs(&got), ["a", "b", "c"]);
    }

    #[test]
    fn emitted_refs_attach_beside_the_returned_ones() {
        let returned = json!({"shot": {"imageRef": "a"}});
        let emitted = json!(["b", "not-captured"]);
        let report = select_attached_images(
            &ScreenRunStatus::Completed,
            Some(&returned),
            Some(&emitted),
            held(),
            false,
        );
        assert_eq!(refs(&report.images), ["a", "b"]);
        assert_eq!(report.dropped_count, 1);
        assert_eq!(report.dropped_image_refs, ["c"]);
    }

    #[test]
    fn all_named_images_attached_produces_zero_dropped_and_no_note() {
        let emitted = json!(["a", "b", "c"]);
        let report = select_attached_images(
            &ScreenRunStatus::Completed,
            None,
            Some(&emitted),
            held(),
            false,
        );
        assert_eq!(refs(&report.images), ["a", "b", "c"]);
        assert_eq!(report.dropped_count, 0);
        assert!(report.dropped_image_refs.is_empty());
        assert_eq!(report.dropped_reason, None);
        assert!(report.dropped_note().is_none());
    }

    #[test]
    fn a_completed_cell_naming_none_gets_its_latest_capture_and_reports_dropped() {
        let returned = json!({"title": "Example", "list": ["x"]});
        let report = select_attached_images(
            &ScreenRunStatus::Completed,
            Some(&returned),
            None,
            held(),
            false,
        );
        assert_eq!(refs(&report.images), ["c"]);
        assert_eq!(report.captured_count, 3);
        assert_eq!(report.dropped_count, 2);
        assert_eq!(report.dropped_image_refs, ["a", "b"]);
        assert_eq!(
            report.dropped_reason,
            Some(DroppedImagesReason::OnlyLatestKept)
        );
        let note = report.dropped_note().expect("dropped note");
        assert!(note.contains("2 of 3 captured screenshots were dropped"));
        assert!(note.contains("only attaches its latest capture"));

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
    fn a_cell_that_ends_early_keeps_the_screenshots_it_had_taken() {
        for status in [
            ScreenRunStatus::Failed,
            ScreenRunStatus::Stopped,
            ScreenRunStatus::Deadline,
            ScreenRunStatus::ResourceExhausted,
        ] {
            // Three screenshots, then the fourth is refused: the cell throws and returns nothing.
            let report = select_attached_images(&status, None, None, held(), false);
            assert_eq!(refs(&report.images), ["a", "b", "c"], "{status:?}");
            assert_eq!((report.captured_count, report.dropped_count), (3, 0));
            assert!(report.dropped_note().is_none());
            // Naming one of them does not take the others away.
            let report = select_attached_images(&status, None, Some(&json!(["b"])), held(), false);
            assert_eq!(refs(&report.images), ["a", "b", "c"], "{status:?}");
        }
    }

    #[test]
    fn cells_that_filled_a_secret_stay_closed_and_report_dropped() {
        let returned = json!({"shot": {"imageRef": "a"}});
        for status in [
            ScreenRunStatus::Failed,
            ScreenRunStatus::Stopped,
            ScreenRunStatus::Deadline,
            ScreenRunStatus::ResourceExhausted,
        ] {
            let report =
                select_attached_images(&status, Some(&returned), Some(&json!(["b"])), held(), true);
            assert!(report.images.is_empty(), "{status:?} carries no images");
            assert_eq!(report.dropped_count, 3);
            assert_eq!(report.dropped_image_refs, ["a", "b", "c"]);
            assert_eq!(
                report.dropped_reason,
                Some(DroppedImagesReason::CellIncomplete)
            );
            let note = report.dropped_note().expect("incomplete note");
            assert!(note.contains("3 of 3 captured screenshots were dropped"));
            assert!(note.contains("did not complete"));
            assert!(attached_images(&status, None, None, held(), true).is_empty());
        }
        let secret_report = select_attached_images(
            &ScreenRunStatus::Completed,
            Some(&json!(1)),
            None,
            held(),
            true,
        );
        assert!(
            secret_report.images.is_empty(),
            "a cell that filled a secret gets no automatic image"
        );
        assert_eq!(secret_report.dropped_count, 3);
        assert_eq!(
            secret_report.dropped_reason,
            Some(DroppedImagesReason::SecretFillOmitted)
        );
        assert!(
            secret_report
                .dropped_note()
                .expect("secret note")
                .contains("filled a secret")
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
