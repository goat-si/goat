//! Deterministic stale-element recovery for pre-dispatch `NotSent` element-token refusals.
//!
//! Safety invariants (fail-closed):
//! - Runs ONLY on pre-dispatch `Effect::NotSent` (`!effect_started && !possible_commit`) stale
//!   element refusals (`stale_element_token`, `stale_snapshot`, `stale_observation`, `stale_token`,
//!   `element_not_found`, `stale_reference`), capped at 1 recovery attempt per input call.
//! - Requires the exact same `(pid, window_id)` across re-observation.
//! - Never recovers secure fields (`AXSecureTextField` role or subrole).
//! - Tiered matching requires `matches.len() == 1` at each tier:
//!   1. Exact `id` + normalized `role`
//!   2. Exact normalized `role` + non-empty `name` + exact `ancestor_roles`
//!   3. Exact normalized `role` + non-empty `name` + frame proximity (<= 24pt) — FORBIDDEN whenever
//!      `(role, name)` occurs more than once in the window (prevents mis-clicking shifted list/table
//!      "Delete" buttons).

use std::collections::HashMap;

use super::ax_text::is_secure_ax_role_or_subrole;
use super::frames::Rect;
use super::observe_read::DesktopRow;

/// Maximum Euclidean center distance (window points) allowed for Tier 3 frame proximity recovery.
pub const MAX_FRAME_DRIFT_PT: f64 = 24.0;

#[derive(Debug, Clone, PartialEq)]
pub struct ElementFingerprint {
    pub role: String,
    pub subrole: Option<String>,
    pub id: Option<String>,
    pub name: String,
    pub pairing_title: Option<String>,
    pub ancestor_roles: Vec<String>,
    pub frame: Option<Rect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryCandidate {
    pub driver_token: String,
    pub fingerprint: ElementFingerprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryTier {
    ExactIdAndRole,
    RoleNameAndAncestors,
    UniqueRoleNameAndFrame,
}

impl RecoveryTier {
    pub const fn evidence_tag(self) -> &'static str {
        match self {
            Self::ExactIdAndRole => "observed:element_recovered:id",
            Self::RoleNameAndAncestors => "observed:element_recovered:ancestors",
            Self::UniqueRoleNameAndFrame => "observed:element_recovered:frame",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredElement {
    pub driver_token: String,
    pub tier: RecoveryTier,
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
        .filter(|s| !s.is_empty())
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
    if target_name.is_empty() {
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

/// Where each token of an earlier read of a window went in a later one. A driver retires every token
/// when it reads the window again. Rows that are the same in order pair by place; otherwise a row
/// pairs only when it is the one match in both reads. A token without a certain match is left out.
pub fn carried_tokens(before: &[DesktopRow], after: &[DesktopRow]) -> HashMap<String, String> {
    let alike = |a: &DesktopRow, b: &DesktopRow| {
        a.role == b.role
            && a.id == b.id
            && a.name == b.name
            && a.index == b.index
            && a.parent == b.parent
    };
    let mut carried = HashMap::new();
    if before.len() == after.len() && before.iter().zip(after).all(|(a, b)| alike(a, b)) {
        carried.extend(
            before
                .iter()
                .zip(after)
                .map(|(a, b)| (a.driver_token.clone(), b.driver_token.clone())),
        );
    } else {
        let candidates = |rows: &[DesktopRow]| -> Vec<RecoveryCandidate> {
            rows.iter()
                .map(|row| RecoveryCandidate {
                    driver_token: row.driver_token.clone(),
                    fingerprint: fingerprint_from_row(row, rows, None, None),
                })
                .collect()
        };
        let (old, new) = (candidates(before), candidates(after));
        for row in &old {
            let only = |rows: &[RecoveryCandidate]| recover_element(&row.fingerprint, rows, true);
            if only(&old).is_some_and(|own| own.driver_token == row.driver_token)
                && let Some(now) = only(&new)
            {
                carried.insert(row.driver_token.clone(), now.driver_token);
            }
        }
    }
    carried.retain(|old, new| !old.is_empty() && !new.is_empty());
    carried
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: usize, token: &str, name: &str) -> DesktopRow {
        DesktopRow {
            role: "AXButton".into(),
            name: name.into(),
            driver_token: token.into(),
            index: Some(index),
            ..DesktopRow::default()
        }
    }

    #[test]
    fn tokens_carry_over_only_to_a_certain_match() {
        let before = [
            row(0, "a", "Delete"),
            row(1, "b", "Delete"),
            row(2, "c", "Save"),
        ];
        let same = [
            row(0, "x", "Delete"),
            row(1, "y", "Delete"),
            row(2, "z", "Save"),
        ];
        let carried = carried_tokens(&before, &same);
        assert_eq!((carried["a"].as_str(), carried["b"].as_str()), ("x", "y"));
        assert_eq!(carried["c"], "z");
        // One Delete is gone, and nothing says which.
        let fewer = [row(0, "x", "Delete"), row(1, "z", "Save")];
        assert!(!carried_tokens(&before, &fewer).contains_key("a"));
        assert!(!carried_tokens(&before, &fewer).contains_key("b"));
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
            },
        }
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
