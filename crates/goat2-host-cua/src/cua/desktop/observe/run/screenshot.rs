//! Records a picture of the window as what later points and zooms are measured in.

use super::super::*;

/// The picture and its metadata. An ephemeral one leaves nothing a later call could crop or point into.
pub(super) fn record_screenshot(
    observations: &mut ScreenObservations,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    args: &Map<String, Value>,
    state: &Map<String, Value>,
    observation_id: &str,
    picture: Option<&SizedImage>,
) -> Result<(SizedImage, Value), ObserveError> {
    let integer = |key: &str| {
        state
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0 && *n > 0.0 && *n <= 9_007_199_254_740_991.0)
    };
    let shot_bounds = state
        .get("window_bounds")
        .filter(|b| b.is_object())
        .and_then(bounds_of);
    if let Some(shot_bounds) = shot_bounds {
        bound.window_bounds = Some(shot_bounds);
        // Once shown wrong, the basis stays dropped until the next tree read.
        if bound
            .frames_basis
            .is_some_and(|b| !same_rect(b, shot_bounds))
        {
            bound.frames_basis = None;
        }
    }
    // A capture is built from the reply's picture; a reply without one fails like a capture
    // that could not be built.
    let Some(picture) = picture.cloned() else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let part = ImagePart {
        width: f64::from(picture.width),
        height: f64::from(picture.height),
        mime_type: picture.mime_type.clone(),
        bytes: String::new(),
    };
    let mut next_id = || uuid::Uuid::new_v4().to_string();
    let Some(captured) = build_screenshot_capture(
        ScreenshotInput {
            call_id: call.call_id,
            target_id: &bound.target_id,
            observation_id,
            state,
            image_part: Some(&part),
            width: integer("screenshot_width"),
            height: integer("screenshot_height"),
            window: i64::try_from(bound.pid)
                .ok()
                .map(|pid| (pid, bound.window_id)),
        },
        &mut next_id,
    ) else {
        return Err(err("downstream_failure", OBSERVE_AND_RETRY));
    };
    let mut metadata = captured.metadata;
    let ephemeral = crate::cua::desktop::ephemeral_screenshot::requests_ephemeral_screenshot(args);
    if ephemeral {
        // Ephemeral final window screenshots are single-use visual verification frames: never
        // populate `observations.index` (`cached_zoom`), `bound.screenshots`, `bound.latest_screenshot`,
        // or `bound.last_screenshot_hash`.
        if let Some(map) = metadata.as_object_mut() {
            map.insert("ephemeral".into(), json!(true));
        }
    } else {
        put_window_region(observations, &bound.target_id, observation_id, &metadata);
        bound.screenshots.insert(
            captured.shot_basis.region_id.clone(),
            captured.shot_basis.clone(),
        );
        bound.latest_screenshot = Some(captured.shot_basis);
        bound.latest_not_clickable = false;
        bound.points_stale = None;
        note_occluded_web_area(bound, state, &mut metadata);
    }
    Ok((picture, metadata))
}
