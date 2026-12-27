//! The access rules of the native session and its children while it lives: what a new runtime or interaction
//! mode writes, for a turn ([super::turns]) and for a settings change ([super::control]).

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use goat2_contracts::{ProviderInteractionMode, RuntimeMode};
use goat2_engine_api::TurnStartResult;
use serde_json::Value;

use super::{
    Inner,
    api::{READ_TIMEOUT, within},
    state::text,
    turns::{UNOWNED, declined, metadata_of, truthy_entry, unknown},
};
use crate::{
    runtime::http::HttpError,
    seam::{LogLevel, Settings},
    v1::permissions::{
        Parent, Rule, child_policy, has_written_policy, owns_plan_deny, parent_permission_bases,
        parse_rules, permission_update_needed, rules_json, session_base, session_policy,
    },
};

const POLICY_UNREADABLE: &str = "OpenCode session policy could not be read";
const POLICY_REFUSED: &str = "OpenCode declined the session policy of this mode";
const POLICY_UNCERTAIN: &str = "OpenCode session policy could not be confirmed";
/// How often a child is read again while its first policy is on its way.
const POLICY_POLL: Duration = Duration::from_millis(25);
const MAX_DESCENDANTS: usize = 1024;

impl Inner {
    /// What every policy of this session starts with in `mode`.
    pub(super) fn policy_base(&self, mode: &RuntimeMode) -> Vec<Rule> {
        session_base(mode, &self.folders)
    }

    /// Make the native root session and its descendants follow the modes of `settings` before a prompt runs under
    /// them. What the server holds decides whether anything is written: the session's recorded settings can change
    /// without it (`set_config`).
    ///
    /// Fail-closed: a root policy that cannot be read or is refused declines the turn with nothing changed. Any
    /// later failure ends the session, whose next start writes every policy again.
    pub(super) async fn apply_policy(
        self: &Arc<Self>,
        settings: &Settings,
    ) -> Result<(), TurnStartResult> {
        let deadline = tokio::time::Instant::now() + READ_TIMEOUT;
        let unreadable = || declined(POLICY_UNREADABLE);
        let plan = settings.interaction_mode == ProviderInteractionMode::Plan;
        let root = within(deadline, self.api.session_get(&self.engine_ref))
            .await
            .map_err(|_| unreadable())?;
        let native = parse_rules(root.get("permission")).map_err(|()| unreadable())?;
        let metadata = metadata_of(&root);
        let base = self.policy_base(&settings.runtime_mode);
        let policy = session_policy(&base, plan, &native, metadata.as_ref());
        let root_changes = permission_update_needed(&native, &policy.permission);
        let is_own = {
            let st = self.lock();
            let same = st.s.config.runtime_mode == settings.runtime_mode
                && st.s.config.interaction_mode == settings.interaction_mode;
            if same && !root_changes {
                return Ok(());
            }
            st.active.is_some() || st.s.background.as_ref().is_some_and(|held| !held.settled)
        };
        // Work GOAT does not own keeps the policy it runs under; a turn and held background work are this session's own.
        if !is_own {
            let statuses = within(deadline, self.api.status())
                .await
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| unknown("OpenCode session status could not be checked"))?;
            if self.unowned_active(&statuses) {
                return Err(TurnStartResult::RefusedUnowned {
                    reason: UNOWNED.into(),
                });
            }
        }
        // From here on a child whose creation is routed gets the new mode.
        let (before, known) = {
            let mut st = self.lock();
            let before = (
                st.s.config.runtime_mode.clone(),
                st.s.config.interaction_mode.clone(),
            );
            st.s.config.runtime_mode = settings.runtime_mode.clone();
            st.s.config.interaction_mode = settings.interaction_mode.clone();
            (before, st.s.child_policies.len())
        };
        if root_changes {
            if policy.dropped_unverified_allows {
                self.sink.log(
                    LogLevel::Warn,
                    &format!(
                        "OpenCode session {}: unverified allow overrides were dropped",
                        self.engine_ref
                    ),
                );
            }
            let update = self.api.update(
                &self.engine_ref,
                rules_json(&policy.permission),
                Value::Object(policy.metadata),
            );
            if let Err(error) = within(deadline, update).await {
                let mut guard = self.lock();
                let st = &mut *guard;
                let refused = matches!(error, HttpError::Status { status, .. } if status < 500);
                if refused && st.s.child_policies.len() == known {
                    (st.s.config.runtime_mode, st.s.config.interaction_mode) = before;
                    return Err(declined(POLICY_REFUSED));
                }
                self.broken_locked(st, POLICY_UNCERTAIN);
                return Err(declined(POLICY_UNCERTAIN));
            }
        }
        let parent = Parent {
            base: &base,
            plan,
            was_plan: owns_plan_deny(metadata.as_ref()),
            subagents_denied: self.subagents_denied,
        };
        let bases = parent_permission_bases(&native, metadata.as_ref());
        if self
            .apply_child_policies(&parent, &bases, deadline)
            .await
            .is_err()
        {
            self.broken(POLICY_UNCERTAIN);
            return Err(declined(POLICY_UNCERTAIN));
        }
        Ok(())
    }

    /// Give every descendant the root's new policy. The server is asked for them after the root was written: an
    /// earlier child is in its answer, and a later one inherits the new rules.
    async fn apply_child_policies(
        &self,
        parent: &Parent<'_>,
        bases: &[Vec<Rule>],
        deadline: tokio::time::Instant,
    ) -> Result<(), ()> {
        let mut pending: Vec<String> = vec![self.engine_ref.clone()];
        pending.extend(self.lock().s.child_sessions.iter().cloned());
        let mut found: BTreeSet<String> = pending.iter().cloned().collect();
        while let Some(id) = pending.pop() {
            let listed = match within(deadline, self.api.children(&id)).await {
                Ok(listed) => listed,
                Err(HttpError::Status { status: 404, .. }) => continue,
                Err(_) => return Err(()),
            };
            for child in listed.as_array().ok_or(())? {
                let child = text(child, "id").ok_or(())?;
                if found.insert(child.to_owned()) {
                    if found.len() > MAX_DESCENDANTS {
                        return Err(());
                    }
                    pending.push(child.to_owned());
                }
            }
        }
        found.remove(&self.engine_ref);
        for id in found {
            // A child whose creation was not routed yet gets its policy here, and only here.
            let routed = {
                let mut st = self.lock();
                st.s.child_sessions.insert(id.clone());
                !st.s.child_policies.insert(id.clone())
            };
            let child = loop {
                let child = match within(deadline, self.api.session_get(&id)).await {
                    Ok(child) => child,
                    // A deleted child has nothing left to restrict.
                    Err(HttpError::Status { status: 404, .. }) => break None,
                    Err(_) => return Err(()),
                };
                let native = parse_rules(child.get("permission"))?;
                let metadata = metadata_of(&child);
                if !routed || has_written_policy(&native, metadata.as_ref()) {
                    break Some((native, metadata));
                }
                // The first policy of a routed child, with the mode before, is still on its way.
                if tokio::time::Instant::now() >= deadline {
                    return Err(());
                }
                tokio::time::sleep(POLICY_POLL).await;
            };
            let Some((native, metadata)) = child else {
                continue;
            };
            let (permission, metadata) = child_policy(parent, &native, bases, metadata.as_ref());
            if permission_update_needed(&native, &permission) {
                let update = self
                    .api
                    .update(&id, rules_json(&permission), Value::Object(metadata));
                within(deadline, update).await.map_err(|_| ())?;
            }
        }
        Ok(())
    }

    /// Whether the native root session runs work.
    pub(super) fn unowned_active(&self, statuses: &Value) -> bool {
        statuses
            .get(&self.engine_ref)
            .filter(|entry| truthy_entry(entry))
            .is_some_and(|entry| text(entry, "type") != Some("idle"))
    }
}
