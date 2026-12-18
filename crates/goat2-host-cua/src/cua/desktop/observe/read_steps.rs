use super::*;

/// The read settings the sheet and ghost-window steps share with the main read.
pub(super) struct ReadPlan<'s> {
    pub(super) capture: bool,
    pub(super) limit: usize,
    pub(super) filtered: bool,
    pub(super) search: Option<&'s str>,
    pub(super) role_filter: Option<&'s str>,
    pub(super) has_query: bool,
    pub(super) allow_window_replace: bool,
}

impl ReadPlan<'_> {
    /// The driver-side filter of a follow-up read: the query, when the first read needed one.
    fn filter(&self) -> Option<&str> {
        if self.filtered { self.search } else { None }
    }

    /// The driver-side role filter of a follow-up read when role pushdown is active.
    fn filter_role(&self) -> Option<&str> {
        if self.filtered {
            self.role_filter
        } else {
            None
        }
    }
}

/// The `depth` argument: a whole number from 1 to 10, ignored by a capture.
pub(super) fn depth_arg(
    capture: bool,
    args: &Map<String, Value>,
) -> Result<Option<usize>, ObserveError> {
    let depth = if capture { None } else { args.get("depth") };
    Ok(match depth {
        None => None,
        Some(value) => Some(
            value
                .as_f64()
                .filter(|n| n.fract() == 0.0 && (1.0..=10.0).contains(n))
                .map(|n| n as usize)
                .ok_or_else(|| err("invalid_argument", "depth is a whole number from 1 to 10."))?,
        ),
    })
}

/// The read extras a call asks for (`diff_from_snapshot_id`, `compact_tree`,
/// `settle_before_read_ms`, `query_role`, `include_ocr`), each validated.
pub(super) fn read_extras(args: &Map<String, Value>) -> Result<DesktopReadExtras, ObserveError> {
    let diff_from_snapshot_id = match args.get("diff_from_snapshot_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Some(_) => {
            return Err(err(
                "invalid_argument",
                "diff_from_snapshot_id must be a non-empty string.",
            ));
        }
    };
    let compact_tree = match args.get("compact_tree") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(v)) => *v,
        Some(_) => {
            return Err(err("invalid_argument", "compact_tree must be a boolean."));
        }
    };
    let settle_before_read_ms = match args.get("settle_before_read_ms") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64().filter(|ms| *ms <= 500) {
            Some(ms) => Some(ms),
            None => {
                return Err(err(
                    "invalid_argument",
                    "settle_before_read_ms must be an integer from 0 to 500.",
                ));
            }
        },
    };
    let parse_role = |val: Option<&Value>| -> Result<Option<String>, ObserveError> {
        match val {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !crate::cua::js::js_trim(s).is_empty() => Ok(Some(
                crate::cua::js::utf16_prefix(crate::cua::js::js_trim(s), 400).to_owned(),
            )),
            Some(_) => Err(err(
                "invalid_argument",
                "query_role must be a non-empty string.",
            )),
        }
    };
    let snake_role = parse_role(args.get("query_role"))?;
    let camel_role = parse_role(args.get("queryRole"))?;
    let query_role = match (snake_role, camel_role) {
        (Some(a), Some(b)) if a != b => {
            return Err(err(
                "invalid_argument",
                "query_role and queryRole must match when both are provided.",
            ));
        }
        (a, b) => a.or(b),
    };
    let parse_ocr = |val: Option<&Value>| -> Result<Option<bool>, ObserveError> {
        match val {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(v)) => Ok(Some(*v)),
            Some(_) => Err(err("invalid_argument", "include_ocr must be a boolean.")),
        }
    };
    let snake_ocr = parse_ocr(args.get("include_ocr"))?;
    let camel_ocr = parse_ocr(args.get("includeOcr"))?;
    let include_ocr = match (snake_ocr, camel_ocr) {
        (Some(a), Some(b)) if a != b => {
            return Err(err(
                "invalid_argument",
                "include_ocr and includeOcr must match when both are provided.",
            ));
        }
        (a, b) => a.or(b),
    };
    Ok(DesktopReadExtras {
        diff_from_snapshot_id,
        compact_tree,
        settle_before_read_ms,
        query_role,
        include_ocr,
    })
}

/// v1 resolveObservedSheet (without a Go to Folder trigger): the read, or the sheet's parent
/// window when the read landed on a sheet.
pub(super) async fn resolve_sheet(
    driver: &dyn ObserveDriver,
    observations: &mut ScreenObservations,
    reader: &mut Reader<'_>,
    bound: &mut BoundWindow,
    plan: &ReadPlan<'_>,
    reply: EnvelopeReply,
    read_window: u64,
) -> Result<Sheet, ObserveError> {
    // v1 resolveObservedSheet (without a Go to Folder trigger).
    let from = bound.window_id;
    let stay = |reply: EnvelopeReply, state: Map<String, Value>, bound: &BoundWindow| Sheet {
        reply,
        state: if plan.capture {
            state
        } else {
            normalize_sheet_state(&state, plan.filtered)
        },
        parent_id: None,
        followed_sheet: false,
        expected_window_id: from,
        origin: bound.sheet_origin_window_id,
        extra_omitted: Vec::new(),
    };
    Ok(if read_window != from {
        let state = verify(
            bound,
            observations,
            reader,
            &reply,
            read_window,
            plan.has_query,
        )?;
        Sheet {
            parent_id: Some(read_window),
            followed_sheet: true,
            expected_window_id: read_window,
            origin: None,
            ..stay(reply, state, bound)
        }
    } else {
        let state = verify(bound, observations, reader, &reply, from, plan.has_query)?;
        match sheet_parent_id(&state).filter(|p| !plan.capture && *p != from) {
            Some(parent) if driver.now_ms() < reader.call.deadline_ms => {
                reader.retired = true;
                retire(bound, observations);
                let reply = reader
                    .read(
                        bound,
                        plan.limit,
                        plan.filter(),
                        plan.filter_role(),
                        parent,
                        true,
                    )
                    .await?;
                let state = verify(bound, observations, reader, &reply, parent, plan.has_query)?;
                let origin = bound.sheet_origin_window_id.filter(|o| *o != parent);
                Sheet {
                    parent_id: Some(parent),
                    followed_sheet: true,
                    expected_window_id: parent,
                    origin,
                    ..stay(reply, state, bound)
                }
            }
            _ => stay(reply, state, bound),
        }
    })
}

/// CUA-N1: detect hidden/closed ghost windows (`ax_window_unresolved` or an empty unfiltered
/// tree on an off-screen/absent window). Implicit read-only handles safely rebind to a single live
/// replacement window (the sheet is re-read from it); explicit windowId binds or ambiguous
/// replacements fail closed.
pub(super) async fn replace_ghost_window(
    driver: &dyn ObserveDriver,
    observations: &mut ScreenObservations,
    reader: &mut Reader<'_>,
    bound: &mut BoundWindow,
    plan: &ReadPlan<'_>,
    sheet: &mut Sheet,
) -> Result<Option<WindowReplacedNotice>, ObserveError> {
    if plan.capture
        || sheet.followed_sheet
        || !is_ghost_empty_state(&sheet.state, plan.filtered, plan.has_query)
        || driver.now_ms() >= reader.call.deadline_ms
    {
        return Ok(None);
    }
    let mut windows = listed_windows(driver, bound.pid, reader.call.deadline_ms).await?;
    // NEW-P2-CUA-N1-RACE: during AppKit's ~500ms `orderOut:` fade, AX detaches before
    // `CGWindowListCopyWindowInfo` drops `is_on_screen`. Re-poll briefly (bounded by deadline)
    // for an authoritative `!is_on_screen` / absent closure signal; never rebind or evict
    // while `bound.window_id` remains live on-screen.
    for &step_ms in GHOST_FADE_POLL_STEPS_MS {
        if !should_poll_fading_ghost(bound, &sheet.state, windows.as_deref(), driver.now_ms()) {
            break;
        }
        let remaining = reader.call.deadline_ms.saturating_sub(driver.now_ms());
        if remaining <= 0 {
            break;
        }
        driver.sleep_ms(step_ms.min(remaining)).await;
        if driver.now_ms() >= reader.call.deadline_ms {
            break;
        }
        windows = listed_windows(driver, bound.pid, reader.call.deadline_ms).await?;
    }
    match resolve_ghost_window(
        bound,
        &sheet.state,
        windows.as_deref(),
        plan.allow_window_replace,
    ) {
        GhostWindowResolution::NotGhost => Ok(None),
        GhostWindowResolution::Rebind {
            replacement,
            windows,
        } => {
            let from_window_id = bound.window_id;
            let to_window_id = replacement.window_id;
            reader.retired = true;
            retire(bound, observations);
            sheet.reply = reader
                .read(
                    bound,
                    plan.limit,
                    plan.filter(),
                    plan.filter_role(),
                    to_window_id,
                    false,
                )
                .await?;
            let verified = verify(
                bound,
                observations,
                reader,
                &sheet.reply,
                to_window_id,
                plan.has_query,
            )?;
            sheet.state = normalize_sheet_state(&verified, plan.filtered);
            bound.bound_windows = Some(windows);
            sheet.parent_id = Some(to_window_id);
            sheet.expected_window_id = to_window_id;
            sheet.origin = None;
            let title = string(sheet.state.get("window_title"))
                .or_else(|| string(sheet.state.get("title")))
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| replacement.title.clone());
            let notice = WindowReplacedNotice {
                from_window_id,
                to_window_id,
                title,
            };
            push_warning_unique(&mut reader.warnings, &notice.warning_text());
            Ok(Some(notice))
        }
        GhostWindowResolution::WindowGone { candidates } => {
            retire(bound, observations);
            Err(ObserveError {
                evict_target: true,
                error: Box::new(ghost_window_gone_error(bound, &candidates)),
            })
        }
    }
}

/// Indexes a capture's window region under its observation.
pub(super) fn put_window_region(
    observations: &mut ScreenObservations,
    target_id: &str,
    observation_id: &str,
    metadata: &Value,
) {
    let region = &metadata["region"];
    observations.index.put_region(
        target_id,
        observation_id,
        metadata["regionId"].as_str().unwrap_or(""),
        super::super::observations::RegionBounds {
            kind: Some(super::super::observations::RegionKind::Window),
            x: region["x"].as_f64().unwrap_or(0.0),
            y: region["y"].as_f64().unwrap_or(0.0),
            width: region["width"].as_f64().unwrap_or(0.0),
            height: region["height"].as_f64().unwrap_or(0.0),
            pixel_width: metadata["pixelWidth"].as_f64(),
            pixel_height: metadata["pixelHeight"].as_f64(),
            scale: metadata["scale"].as_f64(),
        },
    );
}

/// Flags a Chromium/Electron background paint freeze on a capture's metadata: an occluded web
/// area, or the same picture again after input the window has not painted yet.
pub(super) fn note_paint_freeze(
    bound: &mut BoundWindow,
    state: &Map<String, Value>,
    picture: &SizedImage,
    metadata: &mut Value,
) {
    let shot_hash = screenshot_fingerprint(picture.data_base64.as_bytes());
    let prev_hash = bound.last_screenshot_hash.replace(shot_hash);
    if state_has_ax_web_area(state) {
        bound.has_ax_web_area = true;
    }
    let had_unconsumed_input = std::mem::take(&mut bound.pending_paint_freeze_check)
        || bound.input_driven_at.take().is_some();
    if bound.has_ax_web_area
        && (state_is_occluded(state) || (prev_hash == Some(shot_hash) && had_unconsumed_input))
        && let Some(obj) = metadata.as_object_mut()
    {
        obj.insert("hint".into(), json!(CHROMIUM_BACKGROUND_PAINT_FREEZE_HINT));
    }
}

/// Fingerprint of a capture's encoded bytes for the same-picture check above. It reads eight
/// bytes per step instead of one (a capture is megabytes of base64 on every observe) and mixes in
/// the length. Equal bytes always give equal fingerprints. Only this process compares them, and
/// only against the previous capture of the same window.
fn screenshot_fingerprint(bytes: &[u8]) -> u64 {
    const MIX: u64 = 0x517c_c1b7_2722_0a95;
    let step = |hash: u64, word: u64| (hash.rotate_left(5) ^ word).wrapping_mul(MIX);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut words = bytes.chunks_exact(8);
    for word in &mut words {
        let mut le = [0u8; 8];
        le.copy_from_slice(word);
        hash = step(hash, u64::from_le_bytes(le));
    }
    let mut tail = [0u8; 8];
    tail[..words.remainder().len()].copy_from_slice(words.remainder());
    hash = step(hash, u64::from_le_bytes(tail));
    step(hash, bytes.len() as u64)
}

#[cfg(test)]
mod fingerprint_tests {
    use super::screenshot_fingerprint;

    #[test]
    fn screenshot_fingerprint_is_stable_and_sees_every_bit_and_the_length() {
        let shot: Vec<u8> = (0..77u8).map(|b| b.wrapping_mul(31)).collect();
        let base = screenshot_fingerprint(&shot);
        assert_eq!(base, screenshot_fingerprint(&shot.clone()));
        for at in 0..shot.len() {
            for bit in 0..8 {
                let mut changed = shot.clone();
                changed[at] ^= 1 << bit;
                assert_ne!(
                    screenshot_fingerprint(&changed),
                    base,
                    "byte {at} bit {bit}"
                );
            }
        }
        // Zero padding of the last word does not hide a length change.
        assert_ne!(
            screenshot_fingerprint(&[1, 2, 3]),
            screenshot_fingerprint(&[1, 2, 3, 0])
        );
        assert_ne!(screenshot_fingerprint(&[]), screenshot_fingerprint(&[0]));
    }
}
