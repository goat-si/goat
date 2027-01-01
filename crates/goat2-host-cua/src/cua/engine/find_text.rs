//! app.findText: finds text in the bound window's pixels on this Mac, so a label the accessibility
//! tree does not list can be clicked without a picture going to the model. The computer use helper
//! takes the picture and reads it (WindowTextFinder.swift); the driver never sees this call, so it
//! passes the checks a screenshot passes here, before the helper is asked and again with its answer.

#![allow(
    clippy::result_large_err,
    reason = "AppError is the crate-wide CUA error type"
)]

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

use super::*;
use crate::cua::desktop::frames::{Rect, same_rect};
use crate::cua::desktop::observe::SETTLE_MS;
use crate::cua::helper::{HelperServiceManager, ServiceCallError};

const METHOD: &str = "findWindowText";
/// Helper feature that offers the call.
const FEATURE: &str = "windowText";
const MAX_QUERY_UTF16: usize = 256;
const MAX_LANGUAGES: usize = 8;
const DEFAULT_TIMEOUT_MS: u64 = 1_500;
const MIN_TIMEOUT_MS: u64 = 200;
/// The shared helper client is held for the call, so it stays far shorter than any input's.
const MAX_TIMEOUT_MS: u64 = 3_000;
/// The helper answers within its budget; this is for the answer to arrive.
const ANSWER_TIME: Duration = Duration::from_secs(1);
/// The most matches the helper returns.
const MAX_MATCHES: usize = 20;

/// A checked call.
#[derive(Debug, Clone, PartialEq)]
struct Query {
    text: String,
    accuracy: Option<String>,
    languages: Option<Vec<String>>,
    case_sensitive: bool,
    timeout: Duration,
}

impl Query {
    fn parse(args: &Value) -> Result<Self, AppError> {
        let bad = |message: &'static str| {
            not_sent(
                "invalid_argument",
                message,
                "Call app.findText(text, { accuracy, languages, caseSensitive, timeoutMs }).",
            )
        };
        let given = |key: &str| args.get(key).filter(|v| !v.is_null());
        let text = given("query")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty() && t.encode_utf16().count() <= MAX_QUERY_UTF16)
            .ok_or_else(|| bad("findText needs a text of 1 to 256 characters."))?
            .to_owned();
        let accuracy = match given("accuracy") {
            None => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|a| matches!(*a, "fast" | "accurate"))
                    .ok_or_else(|| bad("accuracy is \"fast\" or \"accurate\"."))?
                    .to_owned(),
            ),
        };
        let languages = match given("languages") {
            None => None,
            Some(value) => Some(
                value
                    .as_array()
                    .filter(|tags| (1..=MAX_LANGUAGES).contains(&tags.len()))
                    .and_then(|tags| {
                        tags.iter()
                            .map(|tag| tag.as_str().filter(|t| is_language_tag(t)))
                            .map(|tag| tag.map(str::to_owned))
                            .collect::<Option<Vec<_>>>()
                    })
                    .ok_or_else(|| bad("languages is a list of 1 to 8 tags such as \"ko-KR\"."))?,
            ),
        };
        let case_sensitive = match given("caseSensitive") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| bad("caseSensitive is a boolean."))?,
        };
        let timeout = match given("timeoutMs") {
            None => DEFAULT_TIMEOUT_MS,
            Some(value) => value
                .as_u64()
                .filter(|ms| (MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(ms))
                .ok_or_else(|| bad("timeoutMs is a whole number from 200 to 3000."))?,
        };
        Ok(Self {
            text,
            accuracy,
            languages,
            case_sensitive,
            timeout: Duration::from_millis(timeout),
        })
    }
}

fn is_language_tag(tag: &str) -> bool {
    (2..=16).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct HelperRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl HelperRect {
    fn is_sound(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|side| side.is_finite())
            && self.width > 0.0
            && self.height > 0.0
    }

    /// Inside a window of this size, a point of rounding allowed.
    fn is_within(&self, window: &Self) -> bool {
        self.is_sound()
            && self.x >= -1.0
            && self.y >= -1.0
            && self.x + self.width <= window.width + 1.0
            && self.y + self.height <= window.height + 1.0
    }
}

#[derive(Debug, Deserialize)]
struct HelperMatch {
    text: String,
    line: String,
    confidence: f64,
    exact: bool,
    approximate: bool,
    bounds: HelperRect,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelperAnswer {
    pid: u64,
    window_id: u64,
    matches: Vec<HelperMatch>,
    total: usize,
    timed_out: bool,
    warming: bool,
    accuracy: String,
    languages: Vec<String>,
    window_bounds: Option<HelperRect>,
    elapsed_ms: u64,
}

fn unreadable() -> AppError {
    not_sent(
        "downstream_failure",
        "The computer use helper's answer could not be read.",
        "Call app.findText() again, or use app.screenshot().",
    )
}

fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// The helper's answer as the cell sees it, and the window place its points count in.
fn find_reply(
    answer: Value,
    pid: u64,
    window_id: u64,
) -> Result<(AppReply, Option<Rect>), AppError> {
    let answer: HelperAnswer = serde_json::from_value(answer).map_err(|_| unreadable())?;
    if answer.pid != pid
        || answer.window_id != window_id
        || !matches!(answer.accuracy.as_str(), "fast" | "accurate")
        || answer.matches.len() > MAX_MATCHES
        || answer.matches.len() > answer.total
    {
        return Err(unreadable());
    }
    let window = if answer.timed_out {
        if answer.total != 0 {
            return Err(unreadable());
        }
        None
    } else {
        Some(
            answer
                .window_bounds
                .filter(HelperRect::is_sound)
                .ok_or_else(unreadable)?,
        )
    };
    let mut matches = Vec::with_capacity(answer.matches.len());
    let mut all_exact_boxes = true;
    for found in &answer.matches {
        let window = window.as_ref().ok_or_else(unreadable)?;
        let b = found.bounds;
        if !b.is_within(window) || found.text.is_empty() || !(0.0..=1.0).contains(&found.confidence)
        {
            return Err(unreadable());
        }
        all_exact_boxes &= !found.approximate;
        let x = tenth((b.x + b.width / 2.0).clamp(0.0, window.width));
        let y = tenth((b.y + b.height / 2.0).clamp(0.0, window.height));
        let mut entry = json!({
            "text": found.text,
            "line": found.line,
            "confidence": found.confidence,
            "exact": found.exact,
            "bounds": {"x": b.x, "y": b.y, "width": b.width, "height": b.height},
            "screen": {
                "x": tenth(window.x + b.x),
                "y": tenth(window.y + b.y),
                "width": b.width,
                "height": b.height,
            },
            "target": {"window": [x, y]},
        });
        if found.approximate {
            entry["approximate"] = json!(true);
        }
        matches.push(entry);
    }
    let mut value = json!({
        "unique": answer.total == 1 && matches.len() == 1 && all_exact_boxes,
        "total": answer.total,
        "truncated": answer.total > matches.len(),
        "timedOut": answer.timed_out,
        "warming": answer.timed_out && answer.warming,
        "accuracy": answer.accuracy,
        "languages": answer.languages,
        "elapsedMs": answer.elapsed_ms,
        "matches": matches,
    });
    if let Some(w) = window {
        value["windowBounds"] = json!({"x": w.x, "y": w.y, "width": w.width, "height": w.height});
    }
    Ok((
        AppReply {
            value,
            effect: Effect::NotSent,
            image: None,
        },
        window.map(|w| Rect {
            x: w.x,
            y: w.y,
            w: w.width,
            h: w.height,
        }),
    ))
}

/// The refusal where no helper can read window text. The cell gets it as a result, so a script that
/// asks for a unique match goes on to a screenshot.
fn unsupported() -> AppReply {
    AppReply {
        value: json!({
            "category": "refused",
            "result": null,
            "warnings": [],
            "evidence": [],
            "refusal": {
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "unsupported",
                "refusalCode": "find_text_unsupported",
                "recoveryAction": "use_different_tool",
                "reason": "Reading window text needs the GOAT computer use helper on macOS 14 or later.",
                "nextStep": "Use app.observe({ query: { text } }), or app.screenshot() and click its [x, y] pixels.",
            },
        }),
        effect: Effect::NotSent,
        image: None,
    }
}

fn helper_refusal(error: ServiceCallError) -> AppError {
    let code = match &error {
        ServiceCallError::Refused { code, .. } => Some(code.as_str()),
        ServiceCallError::NotSent(_) | ServiceCallError::NoAnswer(_) => None,
    };
    match code {
        Some("private") => secure_refusal(),
        Some("paused") => CuaAppEngine::screen_locked_error(),
        Some("appNotApproved" | "app_excluded" | "app_not_approved") => not_sent(
            "app_excluded",
            "This window is excluded from screen capture by privacy mask policy.",
            "Capture only approved, non-excluded application windows.",
        ),
        Some("windowGone") => not_sent(
            "window_gone",
            "The window is gone.",
            "Call screen.discover() and bind a live window.",
        ),
        Some("windowMoved") => not_sent(
            "stale_reference",
            "The window moved or changed size while it was read.",
            "Call app.observe(), then app.findText() again. If it is refused again, use app.screenshot().",
        ),
        Some("screenRecordingNotGranted") => not_sent(
            "computer_use_permission_missing",
            "Screen Recording permission is off for the computer use helper.",
            "Ask the person to allow Screen Recording in GOAT's Computer use settings.",
        ),
        Some("language_unsupported") => not_sent(
            "language_unsupported",
            "This level cannot read the text's language on this Mac.",
            "Leave accuracy and languages out, or pass accuracy \"accurate\" with the language.",
        ),
        _ => not_sent(
            "downstream_failure",
            "The window's text could not be read.",
            "Call app.findText() again, or use app.screenshot().",
        ),
    }
}

impl CuaAppEngine {
    pub(super) async fn find_text(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let query = Query::parse(args)?;
        if !self.screen_capture_enabled() {
            return Err(Self::screen_capture_disabled_error());
        }
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let (app, bundle_id, pid, window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.bundle_id.clone(),
                bound.pid,
                bound.window_id,
            )
        };
        if !self.reads_window_text() {
            return Ok(unsupported());
        }
        if let Some(error) = self.check_host_pid_exclusion(pid) {
            return Err(error);
        }
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        if let Ok(pid32) = u32::try_from(pid) {
            self.promote_live_target(&ctx.thread, pid32, window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        let Some(helper) = self.window_text_helper(inner) else {
            return Ok(unsupported());
        };
        // Same admission as a picture. Nothing read earlier is forgotten here: the window's known
        // password fields are what keeps the next call masked.
        let policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(pid).ok());
        let title = u32::try_from(pid)
            .ok()
            .and_then(|pid32| self.live_target_title(&ctx.thread, pid32, window_id));
        let title = if inner
            .driver
            .as_ref()
            .is_some_and(|driver| driver.seen_as_private(pid, window_id))
        {
            Some(observe::PRIVATE_TITLE.to_owned())
        } else {
            title
        };
        if let Some((_, error)) = observe::privacy_refusal(evaluate_capture_privacy(
            &policy,
            pid,
            bundle_id.as_deref(),
            title.as_deref(),
            self.is_secure_input_active(),
        )) {
            return Err(error);
        }
        let bound = inner
            .bound
            .get(&key)
            .ok_or_else(super::errors_redaction::not_bound)?;
        let masks = secure_masks(bound, &inner.secure_fields)?;
        // Let an input before this call reach the screen, as a screenshot does.
        if bound.needs_settle_before_capture {
            tokio::time::sleep_until(
                (tokio::time::Instant::now() + Duration::from_millis(SETTLE_MS.unsigned_abs()))
                    .min(ctx.deadline),
            )
            .await;
        }
        let mut params = json!({
            "pid": pid,
            "windowId": window_id,
            "apps": bundle_id.iter().collect::<Vec<_>>(),
            "privateMode": policy.private_mode_enabled,
            "query": query.text,
            "caseSensitive": query.case_sensitive,
            "redactRects": masks.rects,
        });
        if let Some(accuracy) = &query.accuracy {
            params["accuracy"] = json!(accuracy);
        }
        if let Some(languages) = &query.languages {
            params["languages"] = json!(languages);
        }
        if let Some(size) = masks.basis {
            params["basis"] = json!({"width": size.w, "height": size.h});
        }
        let watch = self.start_secure_watch();
        let stop_mark = self.capture_stop_mark();
        let answer = self
            .ask_window_text(helper, params, query.timeout, ctx.deadline)
            .await;
        // Judged before any of the answer is looked at.
        if watch.finish(|| self.is_secure_input_active()) {
            return Err(secure_refusal());
        }
        if let Some((_, error)) = self.capture_stop_refusal(&stop_mark) {
            return Err(error);
        }
        let answer = answer?.map_err(helper_refusal)?;
        let (reply, place) = find_reply(answer, pid, window_id)?;
        // The points count from where the window was in the picture; a click carries that place and
        // the driver refuses it once the window has moved.
        if let Some(place) = place
            && let Some(bound) = inner.bound.get_mut(&key)
        {
            bound.window_bounds = Some(place);
            if bound.frames_basis.is_some_and(|b| !same_rect(b, place)) {
                bound.frames_basis = None;
            }
            if masks
                .corner
                .is_some_and(|c| (c.x - place.x).abs() > 1.0 || (c.y - place.y).abs() > 1.0)
            {
                return Err(fields_may_have_moved());
            }
        }
        Ok(reply)
    }

    #[cfg(test)]
    fn window_text_override(&self) -> Option<WindowTextFake> {
        self.window_text_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(all(test, unix))]
    pub(super) fn set_window_text_override(&self, fake: Option<WindowTextFake>) {
        *self
            .window_text_override
            .write()
            .unwrap_or_else(|e| e.into_inner()) = fake;
    }

    /// Whether this computer can have a helper that reads window text.
    fn reads_window_text(&self) -> bool {
        #[cfg(test)]
        if self.window_text_override().is_some() {
            return true;
        }
        cfg!(target_os = "macos")
    }

    /// The bundle of the running helper, when it reads window text.
    fn window_text_helper(&self, inner: &Inner) -> Option<String> {
        #[cfg(test)]
        if self.window_text_override().is_some() {
            return Some("test".into());
        }
        inner
            .driver
            .as_ref()
            .and_then(CuaDriver::helper)
            .filter(|h| h.features.iter().any(|f| f == FEATURE))
            .map(|h| h.bundle_id.clone())
    }

    /// Asks the helper. The outer error is this call's own; the inner one is the helper's.
    pub(super) async fn ask_window_text(
        &self,
        helper: String,
        mut params: Value,
        timeout: Duration,
        deadline: tokio::time::Instant,
    ) -> Result<Result<Value, ServiceCallError>, AppError> {
        let budget = move |left: Duration| {
            let budget = timeout.min(left.checked_sub(ANSWER_TIME)?);
            (budget >= Duration::from_millis(MIN_TIMEOUT_MS)).then_some(budget)
        };
        let late = || {
            not_sent(
                "deadline",
                "Too little time is left in this cell to read the window's text.",
                "Call app.findText() in a new cell.",
            )
        };
        #[cfg(test)]
        if let Some(fake) = self.window_text_override() {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            params["budgetMs"] = json!(budget(left).ok_or_else(late)?.as_millis() as u64);
            return Ok(fake(params));
        }
        // On its own task: a cell that ends drops this future, and a request dropped half way
        // would shut the helper down for every other session. One not sent yet is given up.
        let wanted = Wanted::default();
        let still_wanted = wanted.0.clone();
        let asked = tokio::spawn(async move {
            HelperServiceManager::global()
                .call_active_service_rpc_by(&helper, METHOD, deadline, move |left| {
                    let budget = budget(left).filter(|_| still_wanted.load(Ordering::SeqCst))?;
                    params["budgetMs"] = json!(budget.as_millis() as u64);
                    Some((params, budget + ANSWER_TIME))
                })
                .await
        });
        match asked.await {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) => Err(late()),
            Err(_) => Err(unreadable()),
        }
    }
}

/// Says whether a call still waits for its answer: false once it is dropped.
struct Wanted(Arc<AtomicBool>);

impl Default for Wanted {
    fn default() -> Self {
        Self(Arc::new(AtomicBool::new(true)))
    }
}

impl Drop for Wanted {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The window's password fields to paint over, in window points, and the window size they fit.
struct Masks {
    rects: Vec<RedactRect>,
    basis: Option<Rect>,
    /// Where the window must be for the rectangles to be right, when the read did not say.
    corner: Option<Rect>,
}

fn observe_first(message: &'static str) -> AppError {
    not_sent(
        "stale_reference",
        message,
        "Call app.observe(), then app.findText() again.",
    )
}

fn fields_may_have_moved() -> AppError {
    observe_first("The window has a password field that may have moved since it was read.")
}

/// Refuses while the window's password fields are not known: never read, read through a query, read before an input that
/// may have moved them, or read in a way that leaves their place open.
fn secure_masks(bound: &BoundWindow, known: &SecureFields) -> Result<Masks, AppError> {
    if bound.elements_by_token.is_none() {
        return Err(observe_first(
            "The window has not been read yet, so its password fields are not known.",
        ));
    }
    if bound.read_partial {
        return Err(observe_first(
            "The last read did not list the whole window, so its password fields are not known.",
        ));
    }
    // The read's own basis first: window_bounds can be from before a resize.
    let basis = bound.frames_basis.or(bound.window_bounds);
    let (rects, focused, unknown) = collect_bound_window_secure_state(Some(bound), known, basis);
    if focused {
        return Err(secure_refusal());
    }
    if unknown || (!rects.is_empty() && basis.is_none()) {
        return Err(redaction_failed_refusal("window_basis_unknown"));
    }
    // Without the basis of the last read (dropped once the window is seen elsewhere) the fields
    // could be placed from the window's new corner, beside where they are.
    if !rects.is_empty() && (bound.frames_outdated || bound.frames_basis.is_none()) {
        return Err(fields_may_have_moved());
    }
    // A read that gave no window frame counted from a corner that may be from before a move.
    let read_window = bound
        .frames
        .as_ref()
        .is_some_and(|frames| frames.iter().any(|(_, placed)| placed.window.is_some()));
    let corner = basis.filter(|_| !rects.is_empty() && !read_window);
    Ok(Masks {
        rects,
        basis,
        corner,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(matches: Value, total: usize) -> Value {
        json!({
            "pid": 42, "windowId": 7, "matches": matches, "total": total, "timedOut": false,
            "warming": false, "accuracy": "fast", "languages": ["en-US"], "elapsedMs": 60,
            "windowBounds": {"x": 100.0, "y": 50.0, "width": 500.0, "height": 400.0},
        })
    }

    fn hit(x: f64, approximate: bool) -> Value {
        json!({
            "text": "Save", "line": "Save As", "confidence": 0.5, "exact": false,
            "approximate": approximate,
            "bounds": {"x": x, "y": 20.0, "width": 40.0, "height": 10.0},
        })
    }

    #[test]
    fn a_match_carries_a_click_target_and_both_places() {
        let (reply, place) = find_reply(answer(json!([hit(10.0, false)]), 1), 42, 7).unwrap();
        assert_eq!(reply.effect, Effect::NotSent);
        assert_eq!(reply.value["unique"], true);
        let found = &reply.value["matches"][0];
        assert_eq!(found["target"], json!({"window": [30.0, 25.0]}));
        assert_eq!(found["screen"]["x"], 110.0);
        assert_eq!(found["screen"]["y"], 70.0);
        assert!(found.get("approximate").is_none());
        let place = place.unwrap();
        assert_eq!(
            (place.x, place.y, place.w, place.h),
            (100.0, 50.0, 500.0, 400.0)
        );
    }

    #[test]
    fn unique_needs_one_match_with_its_own_box() {
        let unique = |matches: Value, total: usize| {
            let (reply, _) = find_reply(answer(matches, total), 42, 7).unwrap();
            (
                reply.value["unique"].clone(),
                reply.value["truncated"].clone(),
            )
        };
        assert_eq!(unique(json!([]), 0), (json!(false), json!(false)));
        assert_eq!(
            unique(json!([hit(10.0, true)]), 1),
            (json!(false), json!(false))
        );
        let two = json!([hit(10.0, false), hit(90.0, false)]);
        assert_eq!(unique(two, 2), (json!(false), json!(false)));
        assert_eq!(
            unique(json!([hit(10.0, false)]), 2),
            (json!(false), json!(true))
        );
    }

    #[test]
    fn a_late_answer_says_so_and_moves_no_basis() {
        let mut late = answer(json!([]), 0);
        late["timedOut"] = json!(true);
        late["warming"] = json!(true);
        late.as_object_mut().unwrap().remove("windowBounds");
        let (reply, place) = find_reply(late, 42, 7).unwrap();
        assert!(place.is_none());
        assert_eq!(reply.value["timedOut"], true);
        assert_eq!(reply.value["warming"], true);
        assert_eq!(reply.value["unique"], false);
    }

    #[test]
    fn an_answer_that_does_not_fit_is_refused() {
        let good = answer(json!([hit(10.0, false)]), 1);
        let with = |key: &str, value: Value| {
            let mut changed = good.clone();
            changed[key] = value;
            find_reply(changed, 42, 7).unwrap_err().code()
        };
        assert_eq!(with("windowId", json!(8)), "downstream_failure");
        assert_eq!(with("pid", json!(41)), "downstream_failure");
        assert_eq!(with("total", json!(0)), "downstream_failure");
        assert_eq!(with("timedOut", json!(true)), "downstream_failure");
        assert_eq!(with("windowBounds", Value::Null), "downstream_failure");
        assert_eq!(with("accuracy", json!("best")), "downstream_failure");
        assert_eq!(
            with("matches", json!([hit(480.0, false)])),
            "downstream_failure"
        );
        assert_eq!(
            find_reply(json!({}), 42, 7).unwrap_err().code(),
            "downstream_failure"
        );
    }

    #[test]
    fn helper_errors_are_told_apart_by_their_code_alone() {
        let code = |code: &str| {
            helper_refusal(ServiceCallError::Refused {
                code: code.into(),
                message: "private".into(),
            })
            .code()
        };
        assert_eq!(code("private"), "secure_input_active");
        assert_eq!(code("app_excluded"), "app_excluded");
        assert_eq!(code("windowGone"), "window_gone");
        assert_eq!(code("windowMoved"), "stale_reference");
        assert_eq!(code("language_unsupported"), "language_unsupported");
        assert_eq!(code("recognitionFailed"), "downstream_failure");
        assert_eq!(
            helper_refusal(ServiceCallError::NoAnswer("private".into())).code(),
            "downstream_failure"
        );
    }

    #[test]
    fn a_call_takes_only_what_it_documents() {
        let code = |args: Value| Query::parse(&args).unwrap_err().code();
        for args in [
            json!({}),
            json!({"query": " "}),
            json!({"query": "a".repeat(257)}),
            json!({"query": "a", "accuracy": "best"}),
            json!({"query": "a", "languages": []}),
            json!({"query": "a", "languages": ["ko KR"]}),
            json!({"query": "a", "languages": vec!["en"; 9]}),
            json!({"query": "a", "caseSensitive": "yes"}),
            json!({"query": "a", "timeoutMs": 199}),
            json!({"query": "a", "timeoutMs": 3001}),
            json!({"query": "a", "timeoutMs": 1.5}),
        ] {
            assert_eq!(code(args.clone()), "invalid_argument", "{args}");
        }
        let plain = Query::parse(&json!({"query": "Save"})).unwrap();
        assert_eq!(plain.timeout, Duration::from_millis(DEFAULT_TIMEOUT_MS));
        assert!(!plain.case_sensitive && plain.accuracy.is_none() && plain.languages.is_none());
    }
}
