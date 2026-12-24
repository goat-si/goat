//! Which apps agents may not see or use on a physical iPhone or iPad: the built-in sensitive ones
//! while a person turned blocking on, and always the ones a person added. The person is never
//! limited.

use goat2_contracts::PhoneProtectedApps;

use super::*;

impl PhysicalIosService {
    /// Follows the person's own list of protected apps.
    pub fn set_protected_apps(&self, apps: PhoneProtectedApps) {
        *self
            .protected_apps
            .write()
            .unwrap_or_else(|p| p.into_inner()) = apps.clone();
        self.clear_all_active_live_touches();
        self.backend.set_protected_apps(apps);
    }

    /// Whether an agent has to stay out of `bundle`.
    pub(super) fn blocks_for_agents(&self, bundle: &str) -> bool {
        let id = bundle.trim().to_ascii_lowercase();
        let apps = self
            .protected_apps
            .read()
            .unwrap_or_else(|p| p.into_inner());
        apps.added.contains(&id)
            || (self.block_sensitive_apps()
                && !apps.excluded.contains(&id)
                && is_bundle_blocked(bundle, &self.extra_blocked))
    }

    fn has_agent_app_rules(&self) -> bool {
        self.block_sensitive_apps()
            || !self
                .protected_apps
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .added
                .is_empty()
    }

    /// Refuses while an app agents may not see is in front. Read before and after pixels are taken,
    /// so a picture of an app that came up meanwhile is thrown away.
    pub(super) async fn ensure_agent_may_see(&self, id: &str) -> Result<(), PhysicalIosError> {
        if !self.has_agent_app_rules() {
            return Ok(());
        }
        self.agent_may_meet(&self.backend.foreground_state(id).await?)
    }

    /// Refuses a screen with a protected app anywhere on it, and one where no app could be named
    /// while there are apps to stay out of. The Python bridge never gets a name from the phone, so
    /// agents stay out entirely there while a person protects apps.
    pub(super) fn agent_may_meet(&self, front: &ForegroundState) -> Result<(), PhysicalIosError> {
        if !self.has_agent_app_rules() {
            return Ok(());
        }
        let mut on_screen = front
            .bundle_id
            .iter()
            .chain(&front.observed_bundle_ids)
            .filter(|bundle| !bundle.trim().is_empty())
            .peekable();
        if on_screen.peek().is_none() {
            return Err(PhysicalIosError::ForegroundUnknown);
        }
        if on_screen.any(|bundle| self.blocks_for_agents(bundle)) {
            return Err(PhysicalIosError::BlockedBundle);
        }
        Ok(())
    }

    /// [Self::observe] for an agent.
    pub async fn observe_for_agent(
        &self,
        id: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.observe_for_agent_inner(id, opts).await
    }

    pub(super) async fn observe_for_agent_inner(
        &self,
        id: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.ensure_agent_may_see(&id).await?;
        let seen = self.observe_inner(&id, opts).await?;
        let front = seen.foreground_bundle_id.as_deref();
        let allowed = if front.is_some_and(|bundle| self.blocks_for_agents(bundle)) {
            Err(PhysicalIosError::BlockedBundle)
        } else {
            self.ensure_agent_may_see(&id).await
        };
        if let Err(refused) = allowed {
            // Its refs must not serve a later input either.
            self.observations
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&id);
            return Err(refused);
        }
        Ok(seen)
    }

    /// Marks the apps an agent may not open.
    pub(super) fn mark_blocked_apps(
        &self,
        mut apps: Vec<InstalledAppInfo>,
    ) -> Vec<InstalledAppInfo> {
        for app in &mut apps {
            app.blocked = self.blocks_for_agents(&app.bundle_id);
        }
        apps
    }
}
