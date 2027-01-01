//! What a read says about windows: the app's other ones, and the title of the one it read.

use super::super::*;

/// The app's other windows on screen, such as a chat an input opened or an alert in front, as
/// they stand at this read. The cell's own listing can be from before the window opened (a
/// bind in an earlier cell, an input's after-list) or absent (a launch binds without one), so
/// the read lists the app again while time allows and keeps the cell's listing as fallback.
pub(super) async fn other_windows(
    driver: &dyn ObserveDriver,
    known_windows: Option<&[WindowEntry]>,
    bound: &mut BoundWindow,
    call: &ObserveCall,
    expected_window_id: u64,
) -> Result<Vec<Value>, ObserveError> {
    // The other windows of the shared frame host are other apps.
    if bound.pinned {
        return Ok(Vec::new());
    }
    // Optional: bounded so it never spends the reserve the rest of the cell needs.
    let list_deadline_ms = call.deadline_ms - CELL_RESERVE_MS;
    let fresh = if list_deadline_ms - driver.now_ms() >= MIN_CALL_MS {
        listed_windows(driver, bound.pid, list_deadline_ms).await?
    } else {
        None
    };
    // A listing without the window this read just described is not trusted over the cell's.
    let fresh = fresh.filter(|list| {
        list.iter()
            .any(|w| w.window_id == expected_window_id || w.window_id == bound.window_id)
    });
    if let Some(list) = fresh.as_ref() {
        bound.bound_windows = Some(list.clone());
    }
    Ok(other_windows_of(
        fresh.as_deref().or(known_windows),
        &[bound.window_id, expected_window_id],
    )
    .into_iter()
    .map(|(id, title)| json!({"window_id": id, "title": title}))
    .collect())
}

pub(crate) fn window_title_of(state: &Map<String, Value>) -> Option<String> {
    string(state.get("window_title"))
        .or_else(|| string(state.get("title")))
        .map(str::to_owned)
}
