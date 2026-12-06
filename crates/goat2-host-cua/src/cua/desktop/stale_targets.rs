//! Port of v1 DesktopStaleTargets.ts @ 916b5ccc1b2.
use super::bound::BoundWindow;
use super::observations::ScreenObservations;
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone)]
struct Dropped {
    bundle_id: Option<String>,
    window_id: u64,
    reason: String,
}

#[derive(Debug, Default)]
pub struct StaleTargets {
    dropped: HashMap<String, Dropped>,
    order: VecDeque<String>,
}

impl StaleTargets {
    pub fn record_dropped(
        &mut self,
        target_id: &str,
        bundle_id: Option<String>,
        window_id: u64,
        reason: &str,
    ) {
        if self.dropped.len() >= 4096
            && let Some(oldest) = self.order.pop_front()
        {
            self.dropped.remove(&oldest);
        }
        if !self.dropped.contains_key(target_id) {
            self.order.push_back(target_id.to_owned());
        }
        self.dropped.insert(
            target_id.to_owned(),
            Dropped {
                bundle_id,
                window_id,
                reason: reason.to_owned(),
            },
        );
    }
    pub fn drop_target(
        &mut self,
        targets: &mut HashMap<String, BoundWindow>,
        observations: &mut ScreenObservations,
        target_id: &str,
        reason: &str,
    ) {
        if let Some(bound) = targets.get(target_id) {
            self.record_dropped(target_id, bound.bundle_id.clone(), bound.window_id, reason);
        }
        observations.evict_target(target_id);
        targets.remove(target_id);
    }
    pub fn stale_target_step_for(
        &self,
        bound: Option<&BoundWindow>,
        target_id: &str,
        override_reason: Option<&str>,
    ) -> Option<String> {
        let fallback = bound.map(|b| Dropped {
            bundle_id: b.bundle_id.clone(),
            window_id: b.window_id,
            reason: "invalidated".into(),
        });
        let entry = self.dropped.get(target_id).or(fallback.as_ref())?;
        let why = override_reason.unwrap_or(&entry.reason);
        let reason = match why {
            "permission_denied" | "credentialRevoked" => "Permission was lost.".to_owned(),
            "turn_ended" => "The target was bound in an earlier turn.".to_owned(),
            "different_run" => "The target was bound in a different run.".to_owned(),
            "different_environment" => {
                "The target was bound in a different environment.".to_owned()
            }
            "replaced" => "The window was replaced by another binding.".to_owned(),
            "invalidated" => "The target was invalidated.".to_owned(),
            _ => format!("The control changed ({why})."),
        };
        let rebind = match &entry.bundle_id {
            None => "Use screen.discover() to find the window and bind it again.".to_owned(),
            Some(bundle) => format!(
                "Rebind with screen.app({{ bundle_id: {}, window_id: {} }}).",
                serde_json::to_string(bundle).expect("string serialization"),
                entry.window_id
            ),
        };
        if ["pause", "takeover", "private", "waiting_for_human"].contains(&why) {
            return Some(format!(
                "The person took control ({why}). Wait until they hand it back, then: {rebind}"
            ));
        }
        Some(format!("{reason} {rebind}"))
    }
    pub fn stale_target_step(
        &self,
        targets: &HashMap<String, BoundWindow>,
        target_id: &str,
        override_reason: Option<&str>,
    ) -> Option<String> {
        self.stale_target_step_for(targets.get(target_id), target_id, override_reason)
    }
    pub fn stale_target_for(
        &self,
        bound: Option<&BoundWindow>,
        target_id: Option<&str>,
    ) -> ScreenRunError {
        fail(
            "stale_reference",
            target_id
                .and_then(|id| self.stale_target_step_for(bound, id, None))
                .unwrap_or_else(|| OBSERVE_AND_RETRY.to_owned()),
        )
    }
    pub fn stale_target(
        &self,
        targets: &HashMap<String, BoundWindow>,
        target_id: Option<&str>,
    ) -> ScreenRunError {
        self.stale_target_for(target_id.and_then(|id| targets.get(id)), target_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    // DesktopTargetHostRebind.test.ts:43: bridge refusals name the control change and rebind.
    #[test]
    fn stale_target_rebind_reasons() {
        for (reason, expected) in [
            ("turn_ended", "The target was bound in an earlier turn."),
            ("different_run", "The target was bound in a different run."),
            (
                "takeover",
                "The person took control (takeover). Wait until they hand it back, then:",
            ),
            ("stopped", "The control changed (stopped)."),
            ("permission_denied", "Permission was lost."),
            ("credentialRevoked", "Permission was lost."),
        ] {
            let mut bound = BoundWindow::new(json!({"id":"t"}), 42, 7, "app".into());
            bound.bundle_id = Some("org.example.Editor".into());
            let mut targets = HashMap::from([("t".to_owned(), bound)]);
            let mut stale = StaleTargets::default();
            stale.drop_target(
                &mut targets,
                &mut ScreenObservations::default(),
                "t",
                reason,
            );
            assert_eq!(
                stale.stale_target_step(&targets, "t", None).unwrap(),
                format!(
                    "{expected} Rebind with screen.app({{ bundle_id: \"org.example.Editor\", window_id: 7 }})."
                )
            );
        }
    }
}
