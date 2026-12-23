//! Deterministic stale-element recovery for pre-dispatch `NotSent` element-token refusals.
//!
//! Safety invariants (fail-closed):
//! - Runs ONLY on pre-dispatch `Effect::NotSent` (`!effect_started && !possible_commit`) stale
//!   element refusals (`stale_element_token`, `stale_snapshot`, `stale_observation`, `stale_token`,
//!   `element_not_found`, `stale_reference`), capped at 1 recovery attempt per input call.
//! - Requires the exact same `(pid, window_id)` across re-observation.
//! - Never recovers secure fields (`AXSecureTextField` role or subrole).
//! - Tiered matching requires `matches.len() == 1` at each tier:
//!   1. Exact `id` + normalized `role` — skipped when the target's own read held that id twice
//!   2. Exact normalized `role` + non-empty `name` + exact `ancestor_roles`
//!   3. Exact normalized `role` + non-empty `name` + frame proximity (<= 24pt) — FORBIDDEN whenever
//!      `(role, name)` occurs more than once in the window (prevents mis-clicking shifted list/table
//!      "Delete" buttons).
//! - A target the caller tied to a label (`rowAnchor` / `nearLabel`) keeps that tie: whatever a tier
//!   finds must also be what the anchor picks in the fresh read. A repeated (role, name) is told apart
//!   by the anchor alone, and an anchor that does not prove one control is [Relocation::Ambiguous].

use std::collections::HashMap;

use super::ax_text::is_secure_ax_role_or_subrole;
use super::frames::Rect;
use super::observe_read::DesktopRow;

/// Maximum Euclidean center distance (window points) allowed for Tier 3 frame proximity recovery.
pub const MAX_FRAME_DRIFT_PT: f64 = 24.0;

/// How much closer (window points) the nearest control must be to a `nearLabel` than the next one.
pub const MIN_ANCHOR_MARGIN_PT: f64 = 8.0;

/// The text a caller names to tell controls with the same label apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpatialAnchor {
    /// The control belongs to the row that shows this text.
    pub row_anchor: Option<String>,
    /// The control is the one nearest to this text.
    pub near_label: Option<String>,
}

/// One element an anchor is judged on: its text and where it sits.
#[derive(Debug, Clone, Copy)]
pub struct AnchorRow<'a> {
    pub token: &'a str,
    pub role: &'a str,
    pub id: Option<&'a str>,
    pub name: &'a str,
    pub text: Option<&'a str>,
    pub frame: Option<Rect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElementFingerprint {
    pub role: String,
    pub subrole: Option<String>,
    pub id: Option<String>,
    pub name: String,
    pub pairing_title: Option<String>,
    pub ancestor_roles: Vec<String>,
    pub frame: Option<Rect>,
    /// The label the caller tied this target to, checked again on every relocation.
    pub anchor: Option<SpatialAnchor>,
    /// Where the control sat from its `nearLabel`, center to center, in the read it was named in.
    pub label_offset: Option<(f64, f64)>,
    /// Whether another element of that read had the same role and name. The one that is left later
    /// may be the other one.
    pub repeated: bool,
    /// Whether another element of that read had the same role and id, as the rows of a list built from
    /// one template do. Such an id names no element.
    pub id_repeated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryCandidate {
    pub driver_token: String,
    pub fingerprint: ElementFingerprint,
    /// The row's own text, which an anchor may name when the row has no label.
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryTier {
    ExactIdAndRole,
    RoleNameAndAncestors,
    UniqueRoleNameAndFrame,
    SpatialAnchor,
}

impl RecoveryTier {
    pub const fn evidence_tag(self) -> &'static str {
        match self {
            Self::ExactIdAndRole => "observed:element_recovered:id",
            Self::RoleNameAndAncestors => "observed:element_recovered:ancestors",
            Self::UniqueRoleNameAndFrame => "observed:element_recovered:frame",
            Self::SpatialAnchor => "observed:element_recovered:anchor",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredElement {
    pub driver_token: String,
    pub tier: RecoveryTier,
}

/// Where a stale target went in a fresh read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Relocation {
    Found(RecoveredElement),
    NotFound,
    /// The caller's anchor does not single out one control.
    Ambiguous,
}

/// Returns true ONLY for pre-dispatch `NotSent` stale-element codes where zero input was sent.
pub fn is_recoverable_stale_refusal(
    error_code: &str,
    raw_code: Option<&str>,
    effect_started: bool,
    possible_commit: bool,
) -> bool {
    if effect_started || possible_commit {
        return false;
    }
    let is_stale = |c: &str| {
        matches!(
            c,
            "stale_element_token"
                | "stale_snapshot"
                | "stale_observation"
                | "stale_token"
                | "element_not_found"
                | "stale_reference"
        )
    };
    is_stale(error_code) || raw_code.is_some_and(is_stale)
}

fn norm_role(role: &str) -> String {
    let lower = role.trim().to_ascii_lowercase();
    lower.strip_prefix("ax").unwrap_or(&lower).to_owned()
}

fn norm_text(text: &str) -> String {
    text.trim().to_owned()
}

fn frame_center_distance(a: Rect, b: Rect) -> f64 {
    let ax = a.x + a.w * 0.5;
    let ay = a.y + a.h * 0.5;
    let bx = b.x + b.w * 0.5;
    let by = b.y + b.h * 0.5;
    (ax - bx).hypot(ay - by)
}

fn overlap(a_start: f64, a_len: f64, b_start: f64, b_len: f64) -> f64 {
    (a_start + a_len).min(b_start + b_len) - a_start.max(b_start)
}

/// Whether two frames share a row: they overlap over at least half the height of the lower one.
fn on_same_row(a: Rect, b: Rect) -> bool {
    overlap(a.y, a.h, b.y, b.h) >= a.h.min(b.h) * 0.5
}

/// Whether two frames share a column: any horizontal overlap.
fn in_same_column(a: Rect, b: Rect) -> bool {
    overlap(a.x, a.w, b.x, b.w) > 0.0
}

/// The shortest distance between two frames; 0 when they touch or overlap.
fn frame_gap(a: Rect, b: Rect) -> f64 {
    let dx = (a.x.max(b.x) - (a.x + a.w).min(b.x + b.w)).max(0.0);
    let dy = (a.y.max(b.y) - (a.y + a.h).min(b.y + b.h)).max(0.0);
    dx.hypot(dy)
}

fn usable(frame: Rect) -> bool {
    [frame.x, frame.y, frame.w, frame.h]
        .iter()
        .all(|v| v.is_finite())
        && frame.w > 0.0
        && frame.h > 0.0
}

fn encloses(outer: Rect, inner: Rect) -> bool {
    const SLACK: f64 = 0.5;
    inner.x >= outer.x - SLACK
        && inner.y >= outer.y - SLACK
        && inner.x + inner.w <= outer.x + outer.w + SLACK
        && inner.y + inner.h <= outer.y + outer.h + SLACK
}

/// Whether a label of this role may hold the control it names. A window, a group or a table with the
/// wanted title holds many rows and says nothing about any of them.
fn is_row_like(role: &str) -> bool {
    let role: String = norm_role(role)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    matches!(
        role.as_str(),
        "row"
            | "cell"
            | "tablerow"
            | "tablecell"
            | "outlinerow"
            | "outlineitem"
            | "listitem"
            | "treeitem"
            | "dataitem"
    )
}

/// A label's place, and whether the label is a row or a cell of its own.
#[derive(Clone, Copy)]
struct LabelPlace {
    frame: Rect,
    row_like: bool,
}

/// Whether a control sits on a label's row. A row or cell may be taller than what it holds; any other
/// label has to share at least half of its own height, or a tall sidebar would be on every row.
fn on_label_row(label: LabelPlace, control: Rect) -> bool {
    on_same_row(label.frame, control)
        && (label.row_like
            || overlap(label.frame.y, label.frame.h, control.y, control.h) >= label.frame.h * 0.5)
}

/// The one place that shows `wanted`. A label and the text element inside it are one place, the inner
/// one; two places that show the same text are none. The candidates themselves never count.
fn label_frame(wanted: &str, rows: &[AnchorRow<'_>], candidates: &[&str]) -> Option<LabelPlace> {
    let wanted = wanted.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    let shows = |row: &AnchorRow<'_>| {
        [Some(row.name), row.text]
            .into_iter()
            .flatten()
            .any(|shown| shown.trim().to_lowercase() == wanted)
    };
    let holds_a_candidate = |frame: Rect| {
        rows.iter()
            .filter(|row| candidates.contains(&row.token))
            .filter_map(|row| row.frame)
            .any(|control| encloses(frame, control))
    };
    let mut found: Option<LabelPlace> = None;
    for row in rows
        .iter()
        .filter(|row| !candidates.contains(&row.token) && shows(row))
    {
        // A label that cannot be placed might be a second one, so it proves nothing.
        let frame = row.frame.filter(|frame| usable(*frame))?;
        let place = LabelPlace {
            frame,
            row_like: is_row_like(row.role),
        };
        if holds_a_candidate(frame) && !place.row_like {
            continue;
        }
        found = match found {
            None => Some(place),
            Some(kept) if encloses(kept.frame, frame) => Some(place),
            Some(kept) if encloses(frame, kept.frame) => Some(kept),
            Some(_) => return None,
        };
    }
    found
}

/// The one candidate `anchor` proves, or `None` when it does not single one out. Every candidate needs
/// a frame: one that cannot be placed could be the right one.
pub fn pick_by_anchor<'a>(
    candidates: &[&'a str],
    rows: &[AnchorRow<'_>],
    anchor: &SpatialAnchor,
) -> Option<&'a str> {
    let mut placed: Vec<(&'a str, Rect)> = Vec::with_capacity(candidates.len());
    for token in candidates {
        let mut own = rows.iter().filter(|row| row.token == *token);
        let frame = own.next()?.frame.filter(|frame| usable(*frame))?;
        // A read that repeats a token cannot say which place is meant.
        if own.next().is_some() {
            return None;
        }
        placed.push((token, frame));
    }
    if anchor.row_anchor.is_none() && anchor.near_label.is_none() {
        return None;
    }
    if let Some(row_text) = anchor.row_anchor.as_deref() {
        let label = label_frame(row_text, rows, candidates)?;
        placed.retain(|(_, frame)| on_label_row(label, *frame));
    }
    if let Some(near) = anchor.near_label.as_deref() {
        let label = label_frame(near, rows, candidates)?.frame;
        let mut by_gap: Vec<(f64, &'a str, Rect)> = placed
            .iter()
            .map(|(token, frame)| (frame_gap(label, *frame), *token, *frame))
            .collect();
        by_gap.sort_by(|a, b| a.0.total_cmp(&b.0));
        let nearest = by_gap.first()?.0;
        by_gap.retain(|(gap, _, _)| gap - nearest < MIN_ANCHOR_MARGIN_PT);
        if by_gap.len() > 1 {
            by_gap.retain(|(_, _, frame)| in_same_column(label, *frame));
        }
        placed = by_gap
            .into_iter()
            .map(|(_, token, frame)| (token, frame))
            .collect();
    }
    match placed.as_slice() {
        [(token, _)] => Some(*token),
        _ => None,
    }
}

/// Builds an [ElementFingerprint] from a [DesktopRow] and its resolved window frame.
pub fn fingerprint_from_row(
    row: &DesktopRow,
    all_rows: &[DesktopRow],
    frame: Option<Rect>,
    subrole: Option<String>,
) -> ElementFingerprint {
    let mut ancestors = Vec::new();
    let mut current_parent = row.parent;
    let mut hops = 0usize;
    while let Some(parent_idx) = current_parent
        && hops < 8
    {
        if let Some(parent_row) = all_rows.iter().find(|r| r.index == Some(parent_idx)) {
            ancestors.push(norm_role(&parent_row.role));
            current_parent = parent_row.parent;
        } else {
            break;
        }
        hops += 1;
    }
    ElementFingerprint {
        role: row.role.clone(),
        subrole,
        id: row.id.clone().filter(|s| !s.trim().is_empty()),
        name: row.name.clone(),
        pairing_title: row.pairing_title.clone(),
        ancestor_roles: ancestors,
        frame,
        anchor: None,
        label_offset: None,
        repeated: false,
        id_repeated: false,
    }
}

/// Completes a target's fingerprint with what only its own read can say: whether its role and name
/// repeated there, and how it sat from the label the caller tied it to.
pub fn fingerprint_target(
    mut target: ElementFingerprint,
    token: &str,
    rows: &[AnchorRow<'_>],
    anchor: Option<SpatialAnchor>,
) -> ElementFingerprint {
    let (role, name) = (norm_role(&target.role), norm_text(&target.name));
    let alike: Vec<&str> = rows
        .iter()
        .filter(|row| norm_role(row.role) == role && norm_text(row.name) == name)
        .map(|row| row.token)
        .collect();
    target.repeated = alike.iter().any(|other| *other != token);
    let id_of = |id: Option<&str>| {
        id.map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    let own_id = id_of(target.id.as_deref());
    target.id_repeated = own_id.is_some()
        && rows.iter().any(|row| {
            row.token != token && norm_role(row.role) == role && id_of(row.id) == own_id
        });
    target.label_offset = anchor
        .as_ref()
        .and_then(|anchor| anchor.near_label.as_deref())
        .and_then(|near| label_offset(near, token, rows, &alike));
    target.anchor = anchor;
    target
}

fn label_offset(
    near: &str,
    token: &str,
    rows: &[AnchorRow<'_>],
    alike: &[&str],
) -> Option<(f64, f64)> {
    let label = label_frame(near, rows, alike)?.frame;
    let frame = rows
        .iter()
        .find(|row| row.token == token)?
        .frame
        .filter(|frame| usable(*frame))?;
    let center = |r: Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
    let ((lx, ly), (fx, fy)) = (center(label), center(frame));
    Some((fx - lx, fy - ly))
}

/// [recover_element] for a target the caller may have tied to a label. Without an anchor this is
/// [recover_element]. With one, only the control the anchor picks among the elements that share the
/// target's role and name (or its id) is an answer.
pub fn relocate_element(
    target: &ElementFingerprint,
    candidates: &[RecoveryCandidate],
    same_pid_and_window: bool,
) -> Relocation {
    let recovered = recover_element(target, candidates, same_pid_and_window);
    let Some(anchor) = target.anchor.as_ref() else {
        return recovered.map_or(Relocation::NotFound, Relocation::Found);
    };
    let role = norm_role(&target.role);
    if !same_pid_and_window
        || role.is_empty()
        || role == "unknown"
        || is_secure_ax_role_or_subrole(&target.role, target.subrole.as_deref())
    {
        return Relocation::NotFound;
    }
    let name = norm_text(&target.name);
    let mut alike: Vec<&str> = candidates
        .iter()
        .filter(|c| {
            !c.driver_token.is_empty()
                && norm_role(&c.fingerprint.role) == role
                && norm_text(&c.fingerprint.name) == name
        })
        .map(|c| c.driver_token.as_str())
        .collect();
    // An id can outlive a renamed control.
    if let Some(found) = recovered.as_ref()
        && !alike.contains(&found.driver_token.as_str())
    {
        alike = vec![found.driver_token.as_str()];
    }
    if alike.is_empty() {
        return Relocation::NotFound;
    }
    let rows: Vec<AnchorRow<'_>> = candidates
        .iter()
        .map(|c| AnchorRow {
            token: &c.driver_token,
            role: &c.fingerprint.role,
            id: c.fingerprint.id.as_deref(),
            name: &c.fingerprint.name,
            text: c.text.as_deref(),
            frame: c.fingerprint.frame,
        })
        .collect();
    let Some(picked) = pick_by_anchor(&alike, &rows, anchor) else {
        return Relocation::Ambiguous;
    };
    // The nearest control that is left can be another label's: it has to sit where the target sat.
    if let Some(near) = anchor.near_label.as_deref() {
        let now = label_offset(near, picked, &rows, &alike);
        let stayed = target
            .label_offset
            .zip(now)
            .is_some_and(|((ox, oy), (nx, ny))| (ox - nx).hypot(oy - ny) < MIN_ANCHOR_MARGIN_PT);
        if !stayed {
            return Relocation::Ambiguous;
        }
    }
    let secure = candidates.iter().any(|c| {
        c.driver_token == picked
            && is_secure_ax_role_or_subrole(&c.fingerprint.role, c.fingerprint.subrole.as_deref())
    });
    match recovered {
        _ if secure => Relocation::NotFound,
        Some(found) if found.driver_token == picked => Relocation::Found(found),
        Some(_) => Relocation::Ambiguous,
        None => Relocation::Found(RecoveredElement {
            driver_token: picked.to_owned(),
            tier: RecoveryTier::SpatialAnchor,
        }),
    }
}

/// Attempts deterministic single-match element recovery across a fresh full-window candidate list.
/// Returns `None` on any ambiguity, secure field, or window/PID mismatch.
pub fn recover_element(
    target: &ElementFingerprint,
    candidates: &[RecoveryCandidate],
    same_pid_and_window: bool,
) -> Option<RecoveredElement> {
    if !same_pid_and_window {
        return None;
    }
    if is_secure_ax_role_or_subrole(&target.role, target.subrole.as_deref()) {
        return None;
    }
    let target_role = norm_role(&target.role);
    if target_role.is_empty() || target_role == "unknown" {
        return None;
    }

    let safe_candidates: Vec<&RecoveryCandidate> = candidates
        .iter()
        .filter(|c| {
            !c.driver_token.is_empty()
                && !is_secure_ax_role_or_subrole(
                    &c.fingerprint.role,
                    c.fingerprint.subrole.as_deref(),
                )
        })
        .collect();

    // Tier 1: Exact non-empty `id` + normalized `role` (strictly unique).
    if let Some(target_id) = target
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !target.id_repeated)
    {
        let tier1: Vec<&RecoveryCandidate> = safe_candidates
            .iter()
            .copied()
            .filter(|c| {
                norm_role(&c.fingerprint.role) == target_role
                    && c.fingerprint
                        .id
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|cid| cid == target_id)
            })
            .collect();
        if tier1.len() == 1 {
            return Some(RecoveredElement {
                driver_token: tier1[0].driver_token.clone(),
                tier: RecoveryTier::ExactIdAndRole,
            });
        }
        // If `id` matched multiple elements, fail closed rather than falling through.
        if tier1.len() > 1 {
            return None;
        }
    }

    let target_name = norm_text(&target.name);
    if target_name.is_empty() || target.repeated {
        return None;
    }

    let same_role_and_name: Vec<&RecoveryCandidate> = safe_candidates
        .iter()
        .copied()
        .filter(|c| {
            norm_role(&c.fingerprint.role) == target_role
                && norm_text(&c.fingerprint.name) == target_name
        })
        .collect();

    // Tier 2: Exact normalized `role` + `name` + non-empty `ancestor_roles` (strictly unique).
    if !target.ancestor_roles.is_empty() {
        let tier2: Vec<&RecoveryCandidate> = same_role_and_name
            .iter()
            .copied()
            .filter(|c| c.fingerprint.ancestor_roles == target.ancestor_roles)
            .collect();
        if tier2.len() == 1 {
            return Some(RecoveredElement {
                driver_token: tier2[0].driver_token.clone(),
                tier: RecoveryTier::RoleNameAndAncestors,
            });
        }
    }

    // Tier 3: Frame proximity fallback is FORBIDDEN whenever `(role, name)` repeats > 1 in the
    // window (e.g., repeated "Delete" buttons in a list/table where deleting row 1 shifts row 2
    // into row 1's exact frame).
    if same_role_and_name.len() == 1
        && let Some(target_frame) = target.frame
        && let Some(cand_frame) = same_role_and_name[0].fingerprint.frame
        && frame_center_distance(target_frame, cand_frame) <= MAX_FRAME_DRIFT_PT
    {
        return Some(RecoveredElement {
            driver_token: same_role_and_name[0].driver_token.clone(),
            tier: RecoveryTier::UniqueRoleNameAndFrame,
        });
    }

    None
}

/// Where each token of an earlier whole read of a window went in a later one. A driver retires every
/// token when it reads the window again. A row pairs only when it is the one match in both reads.
/// Rows that look alike, such as the Delete buttons of a list, are left out: their place proves
/// nothing, because the list can move without another row, name or number changing.
pub fn carried_tokens(before: &[DesktopRow], after: &[DesktopRow]) -> HashMap<String, String> {
    let candidates = |rows: &[DesktopRow]| -> Vec<RecoveryCandidate> {
        rows.iter()
            .map(|row| RecoveryCandidate {
                driver_token: row.driver_token.clone(),
                fingerprint: fingerprint_from_row(row, rows, None, None),
                text: row.text.clone(),
            })
            .collect()
    };
    let (old, new) = (candidates(before), candidates(after));
    old.iter()
        .filter_map(|row| {
            let only = |rows: &[RecoveryCandidate]| recover_element(&row.fingerprint, rows, true);
            only(&old).filter(|own| own.driver_token == row.driver_token)?;
            Some((row.driver_token.clone(), only(&new)?.driver_token))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: usize, token: &str, name: &str) -> DesktopRow {
        DesktopRow {
            role: if index == 0 { "AXWindow" } else { "AXButton" }.into(),
            name: name.into(),
            driver_token: token.into(),
            index: Some(index),
            parent: (index > 0).then_some(0),
            ..DesktopRow::default()
        }
    }

    #[test]
    fn tokens_carry_over_only_to_a_certain_match() {
        let list = |prefix: &str| {
            ["Doc", "Delete", "Delete", "Delete", "Add"]
                .iter()
                .enumerate()
                .map(|(i, name)| row(i, &format!("{prefix}{i}"), name))
                .collect::<Vec<_>>()
        };
        // Row one was deleted and another scrolled in: every row still looks the same.
        let carried = carried_tokens(&list("old"), &list("new"));
        let certain = HashMap::from([("old4".to_owned(), "new4".to_owned())]);
        assert_eq!(carried, certain, "only Add, and no Delete");
        // Only one Delete is left, and nothing says which it was.
        let left = [
            row(0, "w", "Doc"),
            row(1, "x", "Delete"),
            row(2, "z", "Add"),
        ];
        let carried = carried_tokens(&list("old"), &left);
        assert!((1..4).all(|i| !carried.contains_key(&format!("old{i}"))));
        assert_eq!(carried["old4"], "z");
    }

    fn cand(
        token: &str,
        role: &str,
        id: Option<&str>,
        name: &str,
        ancestors: &[&str],
        frame: Option<Rect>,
    ) -> RecoveryCandidate {
        RecoveryCandidate {
            driver_token: token.to_owned(),
            fingerprint: ElementFingerprint {
                role: role.to_owned(),
                subrole: None,
                id: id.map(str::to_owned),
                name: name.to_owned(),
                pairing_title: None,
                ancestor_roles: ancestors.iter().map(|s| (*s).to_owned()).collect(),
                frame,
                anchor: None,
                label_offset: None,
                repeated: false,
                id_repeated: false,
            },
            text: None,
        }
    }

    fn at(x: f64, y: f64, w: f64, h: f64) -> Option<Rect> {
        Some(Rect { x, y, w, h })
    }

    fn row_anchor(text: &str) -> SpatialAnchor {
        SpatialAnchor {
            row_anchor: Some(text.into()),
            near_label: None,
        }
    }

    fn near_label(text: &str) -> SpatialAnchor {
        SpatialAnchor {
            row_anchor: None,
            near_label: Some(text.into()),
        }
    }

    /// Two list rows 40 pt apart, each with its name on the left and Delete on the right.
    fn list(prefix: &str, names: &[&str]) -> Vec<RecoveryCandidate> {
        let mut out = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let y = 100.0 + 40.0 * i as f64;
            let rows = &["row", "table"];
            let label = format!("{prefix}-name-{name}");
            let button = format!("{prefix}-delete-{name}");
            out.push(cand(
                &label,
                "AXStaticText",
                None,
                name,
                rows,
                at(10.0, y, 80.0, 20.0),
            ));
            out.push(cand(
                &button,
                "AXButton",
                None,
                "Delete",
                rows,
                at(400.0, y, 60.0, 24.0),
            ));
        }
        out
    }

    fn pick(
        candidates: &[&str],
        rows: &[RecoveryCandidate],
        anchor: &SpatialAnchor,
    ) -> Option<String> {
        let rows: Vec<AnchorRow<'_>> = rows
            .iter()
            .map(|c| AnchorRow {
                token: &c.driver_token,
                role: &c.fingerprint.role,
                id: c.fingerprint.id.as_deref(),
                name: &c.fingerprint.name,
                text: c.text.as_deref(),
                frame: c.fingerprint.frame,
            })
            .collect();
        pick_by_anchor(candidates, &rows, anchor).map(str::to_owned)
    }

    #[test]
    fn a_row_anchor_picks_the_control_on_its_row() {
        let rows = list("t", &["Alice", "Bob"]);
        let both = ["t-delete-Alice", "t-delete-Bob"];
        assert_eq!(
            pick(&both, &rows, &row_anchor(" bob ")).as_deref(),
            Some("t-delete-Bob")
        );
        assert_eq!(
            pick(&both, &rows, &row_anchor("Carol")),
            None,
            "no such row"
        );
        // One control left, on another row: the anchor does not fall back to it.
        assert_eq!(pick(&both[..1], &rows, &row_anchor("Bob")), None);
        // Two rows show the same name.
        let twins = list("t", &["Alice", "Alice"]);
        assert_eq!(
            pick(&["t-delete-Alice"], &twins, &row_anchor("Alice")),
            None
        );
    }

    #[test]
    fn a_near_label_needs_eight_points_or_one_control_in_its_column() {
        let label = cand(
            "label",
            "AXStaticText",
            None,
            "Email",
            &[],
            at(100.0, 100.0, 60.0, 16.0),
        );
        let field = |token: &str, x: f64, y: f64| {
            cand(token, "AXButton", None, "Edit", &[], at(x, y, 40.0, 20.0))
        };
        let near = near_label("Email");
        // Gaps of 10 and 18: exactly 8.0 pt apart is enough.
        let clear = vec![
            label.clone(),
            field("a", 170.0, 98.0),
            field("b", 42.0, 98.0),
        ];
        assert_eq!(pick(&["a", "b"], &clear, &near).as_deref(), Some("a"));
        // Gaps of 10 and 17.9, both beside the label: neither is proven.
        let close = vec![
            label.clone(),
            field("a", 170.0, 98.0),
            field("b", 42.1, 98.0),
        ];
        assert_eq!(pick(&["a", "b"], &close, &near), None);
        // As close, but only one of them stands under the label.
        let column = vec![
            label.clone(),
            field("a", 170.0, 98.0),
            field("b", 100.0, 128.0),
        ];
        assert_eq!(pick(&["a", "b"], &column, &near).as_deref(), Some("b"));
        // A control without a frame could be the nearest one.
        let mut unplaced = clear.clone();
        unplaced[2].fingerprint.frame = None;
        assert_eq!(pick(&["a", "b"], &unplaced, &near), None);
        assert_eq!(pick(&["a", "b"], &clear, &SpatialAnchor::default()), None);
    }

    #[test]
    fn a_label_and_the_text_inside_it_are_one_place() {
        let mut rows = list("t", &["Alice", "Bob"]);
        let cell = cand(
            "cell",
            "AXCell",
            None,
            "Bob",
            &[],
            at(0.0, 136.0, 200.0, 28.0),
        );
        rows.insert(0, cell);
        let both = ["t-delete-Alice", "t-delete-Bob"];
        assert_eq!(
            pick(&both, &rows, &row_anchor("Bob")).as_deref(),
            Some("t-delete-Bob")
        );
    }

    #[test]
    fn an_id_that_every_row_shares_names_no_control() {
        let button = |token: &str, id: &str, name: &str| {
            cand(token, "AXButton", Some(id), name, &["row"], None)
        };
        let planned = |rows: &[RecoveryCandidate], at: usize| {
            let placed: Vec<AnchorRow<'_>> = rows
                .iter()
                .map(|c| AnchorRow {
                    token: &c.driver_token,
                    role: &c.fingerprint.role,
                    id: c.fingerprint.id.as_deref(),
                    name: &c.fingerprint.name,
                    text: None,
                    frame: None,
                })
                .collect();
            fingerprint_target(
                rows[at].fingerprint.clone(),
                &rows[at].driver_token,
                &placed,
                None,
            )
        };
        let twins = [
            button("a", "delete", "Delete"),
            button("b", "delete", "Delete"),
        ];
        let target = planned(&twins, 0);
        assert!(target.id_repeated);
        let left = [button("n", "delete", "Delete")];
        assert_eq!(relocate_element(&target, &left, true), Relocation::NotFound);
        // The name still finds a control when it was the only one with that name.
        let named = [button("a", "row", "Alice"), button("b", "row", "Bob")];
        let target = planned(&named, 0);
        let gone = [button("n", "row", "Bob")];
        assert_eq!(relocate_element(&target, &gone, true), Relocation::NotFound);
        let stayed = [button("n", "row", "Alice")];
        assert!(matches!(
            relocate_element(&target, &stayed, true),
            Relocation::Found(_)
        ));
        // An id of its own still counts after a rename.
        let own = [button("a", "save", "Save"), button("b", "quit", "Quit")];
        let renamed = [button("n", "save", "Saved")];
        assert!(matches!(
            relocate_element(&planned(&own, 0), &renamed, true),
            Relocation::Found(_)
        ));
    }

    #[test]
    fn a_window_or_group_with_the_wanted_title_is_no_row() {
        let holder = |role: &str, frame| cand("holder", role, None, "Bob", &[], frame);
        let mut rows = list("t", &["Alice"]);
        rows.insert(0, holder("AXWindow", at(0.0, 0.0, 600.0, 400.0)));
        for anchor in [row_anchor("Bob"), near_label("Bob")] {
            assert_eq!(pick(&["t-delete-Alice"], &rows, &anchor), None);
        }
        // Beside a real label the title is no second place.
        let mut both = list("t", &["Alice", "Bob"]);
        both.insert(0, holder("AXWindow", at(0.0, 0.0, 600.0, 400.0)));
        assert_eq!(
            pick(
                &["t-delete-Alice", "t-delete-Bob"],
                &both,
                &row_anchor("Bob")
            )
            .as_deref(),
            Some("t-delete-Bob")
        );
        // Neither is a tall sidebar beside the list.
        rows[0] = holder("AXGroup", at(-200.0, 0.0, 180.0, 400.0));
        assert_eq!(pick(&["t-delete-Alice"], &rows, &row_anchor("Bob")), None);
        // A row that carries the text itself holds its own controls.
        rows[0] = holder("table row", at(0.0, 90.0, 600.0, 40.0));
        assert_eq!(
            pick(&["t-delete-Alice"], &rows, &row_anchor("Bob")).as_deref(),
            Some("t-delete-Alice")
        );
    }

    #[test]
    fn the_control_left_under_another_label_is_not_the_target() {
        let form = |prefix: &str, names: &[(&str, f64)]| {
            let mut out = Vec::new();
            for (name, y) in names {
                let (label, edit) = (format!("{prefix}-{name}"), format!("{prefix}-edit-{name}"));
                out.push(cand(
                    &label,
                    "AXStaticText",
                    None,
                    name,
                    &["group"],
                    at(10.0, *y, 60.0, 16.0),
                ));
                out.push(cand(
                    &edit,
                    "AXButton",
                    None,
                    "Edit",
                    &["group"],
                    at(90.0, *y, 40.0, 20.0),
                ));
            }
            out
        };
        let old = form("old", &[("Email", 100.0), ("Phone", 160.0)]);
        let rows: Vec<AnchorRow<'_>> = old
            .iter()
            .map(|c| AnchorRow {
                token: &c.driver_token,
                role: &c.fingerprint.role,
                id: c.fingerprint.id.as_deref(),
                name: &c.fingerprint.name,
                text: None,
                frame: c.fingerprint.frame,
            })
            .collect();
        let named = |anchor| {
            fingerprint_target(old[1].fingerprint.clone(), "old-edit-Email", &rows, anchor)
        };
        let target = named(Some(near_label("Email")));
        assert!(target.repeated);
        // The whole form moved down: Email's button still sits beside Email.
        let moved = form("new", &[("Email", 300.0), ("Phone", 360.0)]);
        assert!(matches!(
            relocate_element(&target, &moved, true),
            Relocation::Found(found) if found.driver_token == "new-edit-Email"
        ));
        // Email's own button is gone, its label stayed, and Phone's button is the only one left.
        let mut left = form("new", &[("Email", 100.0), ("Phone", 160.0)]);
        left.remove(1);
        assert_eq!(
            relocate_element(&target, &left, true),
            Relocation::Ambiguous
        );
        // Without a label, a control that had a twin is never found by its name again.
        assert_eq!(
            relocate_element(&named(None), &left, true),
            Relocation::NotFound
        );
    }

    #[test]
    fn relocation_keeps_the_anchor_when_the_list_moves() {
        let old = list("old", &["Alice", "Bob"]);
        let mut target = old[3].fingerprint.clone();
        target.anchor = Some(row_anchor("Bob"));
        // Alice is gone, Bob moved up into her place and Carol arrived.
        let moved = list("new", &["Bob", "Carol"]);
        assert_eq!(
            relocate_element(&target, &moved, true),
            Relocation::Found(RecoveredElement {
                driver_token: "new-delete-Bob".into(),
                tier: RecoveryTier::SpatialAnchor,
            })
        );
        // Bob is gone. The one Delete that is left matches by role, name and ancestors, but it is
        // not Bob's.
        let gone = list("new", &["Carol"]);
        assert!(recover_element(&target, &gone, true).is_some());
        assert_eq!(
            relocate_element(&target, &gone, true),
            Relocation::Ambiguous
        );
        assert_eq!(
            relocate_element(&target, &gone, false),
            Relocation::NotFound
        );
        // Without an anchor the old rule stands.
        target.anchor = None;
        assert_eq!(
            relocate_element(&target, &moved, true),
            Relocation::NotFound
        );
    }

    #[test]
    fn recovers_by_exact_id_and_role() {
        let target = cand(
            "old",
            "AXButton",
            Some("submit-btn"),
            "Send",
            &["group"],
            None,
        )
        .fingerprint;
        let candidates = vec![
            cand(
                "t1",
                "AXButton",
                Some("cancel-btn"),
                "Cancel",
                &["group"],
                None,
            ),
            cand(
                "t2",
                "AXButton",
                Some("submit-btn"),
                "Sending",
                &["toolbar"],
                None,
            ),
        ];
        let recovered = recover_element(&target, &candidates, true).unwrap();
        assert_eq!(recovered.driver_token, "t2");
        assert_eq!(recovered.tier, RecoveryTier::ExactIdAndRole);
    }

    #[test]
    fn refuses_frame_fallback_when_repeated_delete_buttons_exist() {
        let row1_frame = Rect {
            x: 200.0,
            y: 100.0,
            w: 60.0,
            h: 24.0,
        };
        let target = cand(
            "old",
            "AXButton",
            None,
            "Delete",
            &["row", "table"],
            Some(row1_frame),
        )
        .fingerprint;
        // Row 1 was deleted; Row 2 shifted into Row 1's exact frame while Row 3 also says "Delete".
        let candidates = vec![
            cand(
                "row2_del",
                "AXButton",
                None,
                "Delete",
                &["row", "table"],
                Some(row1_frame),
            ),
            cand(
                "row3_del",
                "AXButton",
                None,
                "Delete",
                &["row", "table"],
                Some(Rect {
                    x: 200.0,
                    y: 140.0,
                    w: 60.0,
                    h: 24.0,
                }),
            ),
        ];
        assert!(recover_element(&target, &candidates, true).is_none());
    }

    #[test]
    fn refuses_secure_fields_and_possible_commit_errors() {
        assert!(!is_recoverable_stale_refusal(
            "stale_element_token",
            None,
            false,
            true
        ));
        assert!(!is_recoverable_stale_refusal(
            "stale_element_token",
            None,
            true,
            false
        ));
        assert!(is_recoverable_stale_refusal(
            "driver_refused",
            Some("stale_element_token"),
            false,
            false
        ));

        let mut secure = cand("old", "AXTextField", Some("pw"), "Password", &[], None);
        secure.fingerprint.subrole = Some("AXSecureTextField".into());
        let candidates = vec![secure.clone()];
        assert!(recover_element(&secure.fingerprint, &candidates, true).is_none());
    }
}
