//! The pictures a code cell (`goat_run`) hands back with its answer.

use serde_json::{Value, json};

use crate::screen::app_port::AppImage;

/// The pictures one cell attaches at most. Its answer names the refs of those left out.
const MAX_CELL_IMAGES: usize = 6;
const MAX_CELL_IMAGE_BYTES: usize = 24 * 1024 * 1024;

/// The pictures of a cell's tool calls. Direct calls attach theirs, so a cell does too.
#[derive(Default)]
pub(super) struct CellImages {
    kept: Vec<AppImage>,
    bytes: usize,
    dropped: Vec<String>,
}

impl CellImages {
    pub(super) fn add(&mut self, image: AppImage) {
        let bytes = self.bytes.saturating_add(image.bytes.len());
        if self.kept.len() >= MAX_CELL_IMAGES || bytes > MAX_CELL_IMAGE_BYTES {
            self.dropped.push(image.image_ref);
            return;
        }
        self.bytes = bytes;
        self.kept.push(image);
    }

    /// The pictures to attach. A cell that ended early keeps those it had taken: each came back from a
    /// finished call, which attaches the same picture when it is made directly. (A cell that fills secrets
    /// is a screen cell, with rules of its own.) `value` counts those that are missing: `replayed`
    /// counts screenshots that a resumed cell answered from its journal, which keeps no pictures.
    pub(super) fn attach(
        self,
        completed: bool,
        replayed: usize,
        value: &mut Value,
    ) -> Vec<AppImage> {
        let (kept, mut dropped) = (self.kept, self.dropped);
        if !completed && !kept.is_empty() {
            value["imagesKept"] = json!({
                "count": kept.len(),
                "reason": "taken before the cell ended early",
            });
        }
        if !dropped.is_empty() {
            let count = dropped.len();
            dropped.truncate(MAX_CELL_IMAGES);
            value["imagesOmitted"] = json!({
                "count": count,
                "imageRefs": dropped,
                "reason": "too many or too large for one cell; take them in separate cells",
            });
        }
        if replayed > 0 {
            value["imagesNotReplayed"] = json!({
                "count": replayed,
                "reason": "screenshots taken before the approval are not kept; call device.screenshot again",
            });
        }
        kept
    }
}
