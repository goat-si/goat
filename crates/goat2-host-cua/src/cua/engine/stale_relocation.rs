//! Relocating stale elements in one fresh read, and finding the control a caller tied to a label.
//!
//! Looking an element up again happens only after a pre-dispatch NotSent stale-token refusal, at most
//! once per input or batch, and only while nothing of that input or batch has reached the app. The
//! read-back of a batch value uses the same whole read and sends nothing.

use super::*;
use crate::cua::desktop::ax_text::is_secure_ax_role_or_subrole;
use crate::cua::desktop::element_recovery::{
    AnchorRow, ElementFingerprint, RecoveryCandidate, Relocation, SpatialAnchor,
    fingerprint_from_row, fingerprint_target, is_recoverable_stale_refusal, pick_by_anchor,
    relocate_element,
};
use crate::cua::desktop::observations::ElementRef;

/// How many same-label controls one anchored target may name.
const MAX_ANCHOR_CANDIDATES: usize = 64;

/// The refusal for a target that names more than one control, or an anchor that proves none.
pub(super) fn ambiguous_target() -> AppError {
    not_sent(
        "ambiguous_target",
        "More than one control fits this target, or its label does not single one out.",
        "Read the whole window with app.observe({ diff: false }), then name the control by its number or id, or add rowAnchor or nearLabel with text that appears once beside it.",
    )
}

pub(super) fn stale_target() -> AppError {
    not_sent(
        "stale_reference",
        "The target or element is from an older read.",
        "Observe the window again and use the new references.",
    )
}

/// The label an `elementRef` was tied to by the cell.
pub(super) fn anchor_of(args: &Map<String, Value>) -> Option<SpatialAnchor> {
    let anchor = args.get("elementRef")?.get("anchor")?;
    let text = |key: &str| {
        anchor
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    };
    let anchor = SpatialAnchor {
        row_anchor: text("rowAnchor"),
        near_label: text("nearLabel"),
    };
    (anchor != SpatialAnchor::default()).then_some(anchor)
}

/// Rows with the places the same read gave them.
fn placed_rows<'a>(
    bound: &'a BoundWindow,
    rows: &'a [crate::cua::desktop::observe_read::DesktopRow],
) -> Vec<AnchorRow<'a>> {
    rows.iter()
        .map(|row| AnchorRow {
            token: &row.driver_token,
            role: &row.role,
            id: row.id.as_deref(),
            name: &row.name,
            text: row.text.as_deref(),
            frame: bound
                .frames
                .as_ref()
                .and_then(|frames| frames.get(&row.driver_token))
                .map(|placed| placed.frame),
        })
        .collect()
}

/// One fresh whole read of a window, ready to relocate elements in.
struct FreshTree {
    envelope: Value,
    read_args: Value,
    rows: Vec<crate::cua::desktop::observe_read::DesktopRow>,
    guards: HashMap<String, crate::cua::desktop::guards::GuardElement>,
    frames: crate::cua::desktop::frames::ElementFrames,
    snapshot_id: Option<String>,
    /// False when the read left elements out: a match in it may not be the only one.
    whole: bool,
}

impl FreshTree {
    fn candidates(&self) -> Vec<RecoveryCandidate> {
        self.rows
            .iter()
            .filter(|row| !row.driver_token.is_empty())
            .map(|row| {
                let subrole = self
                    .guards
                    .get(&row.driver_token)
                    .map(|guard| guard.subrole.clone())
                    .filter(|subrole| !subrole.is_empty());
                let frame = self.frames.get(&row.driver_token).map(|p| p.frame);
                RecoveryCandidate {
                    driver_token: row.driver_token.clone(),
                    fingerprint: fingerprint_from_row(row, &self.rows, frame, subrole),
                    text: row.text.clone(),
                }
            })
            .collect()
    }

    /// Makes this read the window's current one.
    fn adopt(self, bound: &mut BoundWindow) {
        crate::cua::desktop::browser_surface::record(
            bound,
            &self.read_args,
            driver_value(&self.envelope),
        );
        bound.full_rows = self.whole.then(|| self.rows.clone());
        bound.empty_fields_known = false;
        bound.rows = Some(self.rows);
        bound.rows_carried = false;
        bound.elements_by_token = Some(self.guards);
        bound.frames = Some(self.frames);
        bound.frames_outdated = false;
        bound.read_partial = !self.whole;
        bound.tree_read_at = None;
        // This read replaced the snapshot the revision belongs to.
        bound.ax_revision = None;
        if let Some(snapshot_id) = self.snapshot_id {
            bound.snapshot_id = Some(snapshot_id);
        }
    }
}

/// What a read between two steps of a batch says about the value the first one wrote.
pub(super) struct BatchReadback {
    pub(super) verdict: crate::cua::desktop::ax_text::AxValueReadbackVerdict,
    /// The field shows neither the wanted value nor a new form of it.
    pub(super) not_taken: bool,
}

/// Whether a reply is a stale-token refusal that proves nothing was sent.
pub(super) fn is_unsent_stale_refusal(reply: &AppReply) -> bool {
    if reply.effect != Effect::NotSent {
        return false;
    }
    let refusal = reply.value.get("refusal");
    let field = |key: &str| refusal.and_then(|r| r.get(key));
    is_recoverable_stale_refusal(
        field("code").and_then(Value::as_str).unwrap_or(""),
        field("refusalCode").and_then(Value::as_str),
        field("effectStarted")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        field("possibleCommit")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    )
}

impl CuaAppEngine {
    /// Captures a pre-dispatch element fingerprint for bounded 1-shot stale-element recovery.
    pub(super) fn capture_element_fingerprint(
        bound: &BoundWindow,
        element_token: Option<&str>,
        anchor: Option<SpatialAnchor>,
    ) -> Option<ElementFingerprint> {
        let token = element_token?;
        let rows = bound.rows.as_ref()?;
        let row = rows.iter().find(|r| r.driver_token == token)?;
        let subrole = bound
            .elements_by_token
            .as_ref()
            .and_then(|m| m.get(token))
            .map(|g| g.subrole.clone())
            .filter(|s| !s.is_empty());
        let frame = bound
            .frames
            .as_ref()
            .and_then(|f| f.get(token).map(|p| p.frame));
        Some(fingerprint_target(
            fingerprint_from_row(row, rows, frame, subrole),
            token,
            &placed_rows(bound, rows),
            anchor,
        ))
    }

    /// Turns a target the cell tied to a label into the one element it means, before anything is
    /// checked or sent. The cell lists the elements that share the role and name; the frames of the
    /// read those references came from decide. Returns `None` when the target has no open choice.
    #[allow(
        clippy::result_large_err,
        reason = "AppError is the crate-wide CUA error type"
    )]
    pub(super) fn resolve_anchored_target(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<Option<Value>, AppError> {
        let Some(map) = args.as_object() else {
            return Ok(None);
        };
        let Some(ids) = map
            .get("elementRef")
            .and_then(|element| element.get("anchor"))
            .and_then(|anchor| anchor.get("candidateIds"))
        else {
            return Ok(None);
        };
        let ids: Vec<&str> = ids
            .as_array()
            .map(|ids| ids.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let Some(anchor) = anchor_of(map) else {
            return Err(ambiguous_target());
        };
        if ids.is_empty() || ids.len() > MAX_ANCHOR_CANDIDATES {
            return Err(ambiguous_target());
        }
        Self::bound_window(inner, ctx)?;
        let key = Self::bound_key(ctx).ok_or_else(super::errors_redaction::not_bound)?;
        let bound = inner
            .bound
            .get(&key)
            .ok_or_else(super::errors_redaction::not_bound)?;
        let element = map
            .get("elementRef")
            .and_then(Value::as_object)
            .ok_or_else(stale_target)?;
        let text = |key: &str| element.get(key).and_then(Value::as_str).unwrap_or("");
        let generation = element.get("surfaceGeneration").and_then(Value::as_u64);
        if text("targetId") != bound.target_id || generation != Some(bound.epoch) {
            return Err(stale_target());
        }
        let index = &inner
            .observations
            .get(&ctx.thread)
            .ok_or_else(stale_target)?
            .index;
        let tokens: Vec<&str> = ids
            .iter()
            .map(|id| {
                index.resolve_element(&ElementRef {
                    id: (*id).to_owned(),
                    target_id: bound.target_id.clone(),
                    observation_id: text("observationId").to_owned(),
                    surface_generation: bound.epoch,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(stale_target)?;
        // A read the host made meanwhile gave these rows new tokens and may have shown another list.
        if bound.rows_carried {
            return Err(stale_target());
        }
        // A filtered read can leave out a second label, and the cell of a cut or paged one has not
        // seen every control that fits.
        if bound.full_rows.is_none() || bound.last_read_cut {
            return Err(ambiguous_target());
        }
        let placed = placed_rows(bound, bound.rows.as_deref().unwrap_or(&[]));
        let picked = pick_by_anchor(&tokens, &placed, &anchor).ok_or_else(ambiguous_target)?;
        let id = tokens
            .iter()
            .position(|token| *token == picked)
            .and_then(|at| ids.get(at))
            .ok_or_else(ambiguous_target)?;
        let mut element = element.clone();
        element.insert("id".into(), json!(id));
        if let Some(kept) = element.get_mut("anchor").and_then(Value::as_object_mut) {
            kept.remove("candidateIds");
        }
        let mut resolved = map.clone();
        resolved.insert("elementRef".into(), Value::Object(element));
        Ok(Some(Value::Object(resolved)))
    }

    /// Reads the window whole, once. `None` when the read could not be made or cannot be trusted.
    async fn read_fresh_tree_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        bound_pid: u64,
        bound_window_id: u64,
    ) -> Result<Option<FreshTree>, AppError> {
        if self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_secure_input_active()
            || deadline_ms(ctx.deadline) - now_ms() < 1500
        {
            return Ok(None);
        }
        let Some(driver) = inner.driver.as_ref() else {
            return Ok(None);
        };
        if driver.is_connection_lost() {
            return Ok(None);
        }
        let read_args = crate::cua::desktop::bound::build_desktop_read_args(
            bound_pid,
            bound_window_id,
            false,
            false,
            false,
            crate::cua::desktop::observe_read::READ_BOUNDS[0],
            None,
            None,
        );
        let env = driver
            .call_envelope("get_window_state", read_args.clone(), ctx.deadline)
            .await;
        if self.dispatch_embedded_daemon_signals(inner, &env.envelope) {
            return Err(AppError::new(
                "stopped_by_person",
                "A person stopped computer use.",
                Effect::Unknown,
            ));
        }
        Self::record_driver_call_outcome(inner, &env.envelope);
        if driver_error(&env.envelope, Some("get_window_state"), None).is_some() {
            return Ok(None);
        }
        let Some(mut state) = driver_value(&env.envelope)
            .and_then(Value::as_object)
            .cloned()
        else {
            return Ok(None);
        };
        if state.get("window_id").and_then(Value::as_u64) != Some(bound_window_id)
            || state.get("degraded") == Some(&Value::Bool(true))
        {
            return Ok(None);
        }
        let window = (bound_pid, bound_window_id);
        let generation = inner.generation;
        inner
            .secure_fields
            .note(window, generation, &state, false, None);
        let _ = scrub_secure_elements_in_tree(&mut state);
        let rows = parse_desktop_tree_state(&state, false, None, false).rows;
        let entries: Vec<Map<String, Value>> = state
            .get("elements")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(|v| v.as_object().cloned()).collect())
            .unwrap_or_default();
        Ok(Some(FreshTree {
            guards: crate::cua::desktop::guards::inspect_tree_elements(&entries, &rows, None, None),
            frames: crate::cua::desktop::frames::element_frames(&entries),
            snapshot_id: state
                .get("snapshot_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            whole: state.get("truncated") != Some(&Value::Bool(true))
                && state.get("elements_complete") != Some(&Value::Bool(false)),
            envelope: env.envelope,
            read_args,
            rows,
        }))
    }

    /// Attempts ONE deterministic stale-element recovery after a pre-dispatch `NotSent` stale
    /// refusal (`!effect_started && !possible_commit`), refreshing `bound`'s tree/elements from a
    /// full read of the same `(pid, window_id)` so the caller can re-run full input guards on the
    /// recovered element token.
    #[allow(
        clippy::too_many_arguments,
        reason = "internal locked helper forwarding bound window identity and refusal reply"
    )]
    pub(super) async fn try_recover_stale_element_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        bound_pid: u64,
        bound_window_id: u64,
        fingerprint: &ElementFingerprint,
        refused_reply: &AppReply,
    ) -> Result<Option<(String, &'static str)>, AppError> {
        if !is_unsent_stale_refusal(refused_reply)
            || is_secure_ax_role_or_subrole(&fingerprint.role, fingerprint.subrole.as_deref())
        {
            return Ok(None);
        }
        let Some(fresh) = self
            .read_fresh_tree_locked(inner, ctx, bound_pid, bound_window_id)
            .await?
        else {
            return Ok(None);
        };
        if fingerprint.anchor.is_some() && !fresh.whole {
            return Ok(None);
        }
        let recovered = match relocate_element(fingerprint, &fresh.candidates(), true) {
            Relocation::Found(recovered) => recovered,
            Relocation::NotFound => return Ok(None),
            Relocation::Ambiguous => return Err(ambiguous_target()),
        };
        if let Some(bound) = inner.bound.get_mut(key) {
            fresh.adopt(bound);
        }
        Ok(Some((
            recovered.driver_token,
            recovered.tier.evidence_tag(),
        )))
    }

    /// Reads a written value back for a batch that goes on. None when no whole read could be made.
    /// The read gives the window new tokens. The elements this step and the ones behind it name follow
    /// it by the rules stale recovery has, anchors included. One that is not certain keeps its old token.
    pub(super) async fn read_back_batch_value_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        written: &super::reliability::PreWriteAxSnapshot,
        named: &[(String, Option<ElementFingerprint>)],
    ) -> Result<Option<BatchReadback>, AppError> {
        let Some((pid, window_id)) = inner.bound.get(key).map(|b| (b.pid, b.window_id)) else {
            return Ok(None);
        };
        let Some(fresh) = self
            .read_fresh_tree_locked(inner, ctx, pid, window_id)
            .await?
            .filter(|fresh| fresh.whole)
        else {
            return Ok(None);
        };
        let Some(bound) = inner.bound.get_mut(key) else {
            return Ok(None);
        };
        let candidates = fresh.candidates();
        let locate = |fingerprint: Option<&ElementFingerprint>| match relocate_element(
            fingerprint?,
            &candidates,
            true,
        ) {
            Relocation::Found(found) => Some(found.driver_token),
            Relocation::NotFound | Relocation::Ambiguous => None,
        };
        let own = named
            .iter()
            .find(|(token, _)| *token == written.element_token)
            .and_then(|(_, fingerprint)| fingerprint.as_ref());
        let found = locate(own);
        let row = fresh
            .rows
            .iter()
            .find(|row| Some(&row.driver_token) == found.as_ref());
        let subrole = found
            .as_ref()
            .and_then(|token| fresh.guards.get(token))
            .map(|guard| guard.subrole.as_str())
            .filter(|subrole| !subrole.is_empty());
        let before = bound.full_rows.as_deref().unwrap_or(&[]);
        let unchanged = !before.is_empty()
            && !fresh.rows.is_empty()
            && crate::cua::desktop::tree_effect::tree_change(before, &fresh.rows).is_none();
        // An earlier step may have changed the field since it was observed, so an old value that equals
        // the wanted one proves nothing: only the value just read does.
        let asked = written.requested_value.as_str();
        let old = written.before_value.as_deref();
        let now = row.and_then(|row| row.text.as_deref());
        let verdict = crate::cua::desktop::ax_text::evaluate_ax_value_readback(
            old.filter(|old| *old != asked),
            asked,
            now,
            row.map_or(written.role.as_str(), |row| row.role.as_str()),
            subrole.or(written.subrole.as_deref()),
            unchanged,
        );
        let differs = matches!(
            verdict,
            crate::cua::desktop::ax_text::AxValueReadbackVerdict::TransformedOrDiverged
        );
        let not_taken = differs
            && now.is_some_and(|now| now != asked && (old == Some(now) || old == Some(asked)));
        let mut carried = HashMap::new();
        let mut uncertain = HashSet::new();
        for (token, fingerprint) in named {
            match locate(fingerprint.as_ref()) {
                // Two steps can name one element by different labels: both have to agree.
                Some(new) if carried.get(token).is_none_or(|kept| *kept == new) => {
                    carried.insert(token.clone(), new);
                }
                _ => {
                    uncertain.insert(token.clone());
                }
            }
        }
        carried.retain(|token, _| !uncertain.contains(token));
        fresh.adopt(bound);
        let target_id = bound.target_id.clone();
        if let Some(seen) = inner.observations.get_mut(&ctx.thread) {
            seen.index.carry_tokens(&target_id, &carried);
        }
        Ok(Some(BatchReadback { verdict, not_taken }))
    }

    /// The same single read for a batch whose first step was refused as stale with nothing sent.
    /// That read retires every token, so every element step has to be found again, or none is used.
    /// On success the cell's references point at the new tokens, and the answer holds one evidence
    /// tag per step that names an element.
    pub(super) async fn relocate_batch_elements_locked(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        steps: &[Option<(String, ElementFingerprint)>],
    ) -> Result<Option<Vec<Option<&'static str>>>, AppError> {
        let Some((pid, window_id)) = inner.bound.get(key).map(|b| (b.pid, b.window_id)) else {
            return Ok(None);
        };
        let Some(fresh) = self
            .read_fresh_tree_locked(inner, ctx, pid, window_id)
            .await?
            .filter(|fresh| fresh.whole)
        else {
            return Ok(None);
        };
        let candidates = fresh.candidates();
        let mut carried = HashMap::new();
        let mut tags = Vec::with_capacity(steps.len());
        for step in steps {
            let Some((old_token, fingerprint)) = step else {
                tags.push(None);
                continue;
            };
            match relocate_element(fingerprint, &candidates, true) {
                Relocation::Found(found) => {
                    tags.push(Some(found.tier.evidence_tag()));
                    carried.insert(old_token.clone(), found.driver_token);
                }
                Relocation::NotFound => return Ok(None),
                Relocation::Ambiguous => return Err(ambiguous_target()),
            }
        }
        let Some(bound) = inner.bound.get_mut(key) else {
            return Ok(None);
        };
        fresh.adopt(bound);
        let target_id = bound.target_id.clone();
        if let Some(seen) = inner.observations.get_mut(&ctx.thread) {
            seen.index.carry_tokens(&target_id, &carried);
        }
        Ok(Some(tags))
    }
}
