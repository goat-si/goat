//! The viewport of a page that goes on running, masked for a person's live view of their own browser.

use super::*;
use crate::screen::bounded_image::decode_as;
use image::{DynamicImage, ImageFormat};

const TRIES: u32 = 3;
/// Least time another try is worth.
const TRY_NEEDS: std::time::Duration = std::time::Duration::from_millis(300);
const QUALITY: u8 = 90;
/// A JPEG block spreads its content this many pixels at most, so the masks reach that much further.
const BLOCK: f64 = 16.0;

/// The picture, or a refusal once what has to be hidden would not hold still. Unlike the agent's screenshot it never
/// stops the page's scripts and animations: a person is using that browser.
pub(crate) async fn masked_running_viewport(handle: &TabHandle) -> Result<DynamicImage, Value> {
    let mut tries = TRIES;
    loop {
        tries -= 1;
        match capture_running(handle).await {
            Err(refusal)
                if refusal["reason"] == MOVED
                    && tries > 0
                    && tokio::time::Instant::now() + TRY_NEEDS < handle.deadline => {}
            done => return done,
        }
    }
}

async fn capture_running(handle: &TabHandle) -> Result<DynamicImage, Value> {
    let screening = Screening::of(handle).await;
    if screening == Screening::Refused {
        return Err(unredactable("image_masking", "prepare", None));
    }
    let unreadable = |phase| unredactable("page_unreadable", phase, None);
    let secrets = if screening == Screening::Full {
        let known = known_secrets(handle).await;
        known.ok_or_else(|| unreadable("prepare"))?
    } else {
        DynamicSecrets::default()
    };
    let before = collect(handle, screening, &secrets, false).await;
    let before = before.ok_or_else(|| unreadable("prepare"))?;
    let params = json!({
        "format": "jpeg", "quality": QUALITY, "captureBeyondViewport": false, "fromSurface": true,
    });
    let shot = handle
        .cdp_raw("Page.captureScreenshot", params, handle.deadline)
        .await
        .map_err(|error| refused(no_picture(&error)))?;
    let moved = || because(MOVED, "page_changed", "verify", Some(&before));
    if Screening::of(handle).await != screening {
        return Err(moved());
    }
    let after = collect(handle, screening, &secrets, false).await;
    let after = after.ok_or_else(|| unreadable("verify"))?;
    // The rest of the page may move as it likes.
    let hidden = mask_rects(&before);
    let (c, now) = (&before.collection, &after.collection);
    let is_same_view = c.origin == now.origin && c.dpr == now.dpr && c.page_scale == now.page_scale;
    if !is_same_view || hidden != mask_rects(&after) {
        return Err(moved());
    }
    let hides_all = [&before, &after]
        .iter()
        .any(|seen| seen.decision.mask_all_text || seen.collection.overflow);
    let picture = shot["data"]
        .as_str()
        .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok())
        .and_then(|jpeg| decode_as(&jpeg, ImageFormat::Jpeg).ok())
        .ok_or_else(|| refused("unavailable"))?;
    let scale = c.dpr * c.page_scale.unwrap_or(1.0);
    let rects: Vec<MaskRect> = if hides_all {
        vec![MaskRect {
            x: 0.0,
            y: 0.0,
            width: f64::from(picture.width()) / scale,
            height: f64::from(picture.height()) / scale,
        }]
    } else {
        hidden.iter().map(|r| r.grown(BLOCK / scale)).collect()
    };
    png_mask::mask_picture(picture, &rects, scale)
        .map_err(|_| unredactable("image_masking", "mask", Some(&before)))
}
