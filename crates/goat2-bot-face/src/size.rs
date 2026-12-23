// Parity-Pair: packages/bot-face/src/engine/sizes.ts
//! What a face does at each size.

use crate::math::finite;
use crate::rig::{Rig, SizeRule as RigSize, rig};

/// What a face of one size does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SizeRule {
    /// Frames per second to draw at. 0 means the face never moves.
    pub fps: u32,
    /// Whether the face looks at the pointer and answers taps and drags.
    pub touch: bool,
    /// Left, top, right and bottom of every picture this size can make, without the shadow.
    pub bounds: [f64; 4],
}

/// The rule for a face drawn this many px wide.
pub fn face_size_rule(size_px: f64) -> SizeRule {
    let rule = size_rule(rig(), size_px);
    SizeRule {
        fps: rule.fps,
        touch: rule.touch,
        bounds: rule.bounds,
    }
}

pub(crate) fn size_rule(rig: &'static Rig, size_px: f64) -> &'static RigSize {
    let px = finite(size_px).floor();
    let fits = rig.sizes.iter().rev().find(|size| px >= size.min_px);
    fits.unwrap_or(&rig.sizes[0])
}
