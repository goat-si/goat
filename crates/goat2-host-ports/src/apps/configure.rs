//! What the owner decides about an installed app: who may use it, where it is at hand, where it connects and what it is
//! given for that.

use std::sync::Arc;

use goat2_host_store::apps::{AppRecord, AppStoreError};
use serde_json::{Value, json};

use super::requests::*;
use super::{Agreed, AppsHub, invalid, store_refusal};
use crate::api::SurfaceError;

impl AppsHub {
    /// One change of an app's grants or settings. A window and a program that were opened with other rights than the app
    /// has now lose their handles with it. A page that is on screen keeps the policy it came with until its window
    /// loads it again. What changes nothing ends nothing, and no window hears of it.
    pub(super) async fn configure(
        self: &Arc<Self>,
        app_id: String,
        agreed: Option<&Agreed>,
        change: impl FnOnce(&mut AppRecord) -> Result<(), AppStoreError> + Send + 'static,
    ) -> Result<Value, Box<SurfaceError>> {
        let _alone = self.alone(&app_id, agreed).await?;
        let id = app_id.clone();
        let configured = self.blocking(move |hub| {
            let before = hub.store.get(&id).map_err(store_refusal)?;
            let after = hub.store.configure(&id, change).map_err(store_refusal)?;
            Ok((before, after))
        });
        let (before, after) = configured.await?;
        let answer = json!({ "app": after.info() });
        if before == after {
            return Ok(answer);
        }
        let of_window = |app: &AppRecord| {
            let granted = &app.permissions;
            let bridges = (granted.storage, granted.composer_chip, app.runner());
            (bridges, app.origins())
        };
        if of_window(&before) != of_window(&after)
            && let Some(render) = &self.parts.render
        {
            render.end_app(&app_id);
        }
        // A program keeps the secrets it was started with.
        if !after.sidecar_consented() || before.secret_bindings() != after.secret_bindings() {
            self.parts.sidecars.stop(&app_id).await;
        }
        self.tell_changed(&app_id);
        Ok(answer)
    }

    pub(super) async fn set_permissions(
        self: &Arc<Self>,
        request: SetPermissions,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let app_id = request.app_id.clone();
        let change = move |app: &mut AppRecord| {
            request.is_for(app)?;
            request.permissions.apply(app)?;
            if let Some(allowed) = request.sidecar_consent {
                app.consent(allowed);
            }
            Ok(())
        };
        self.configure(app_id, agreed, change).await
    }

    pub(super) async fn pin(
        self: &Arc<Self>,
        request: PinRail,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let PinRail {
            app_id,
            slot,
            pinned,
        } = request;
        let change = move |app: &mut AppRecord| app.pin(slot, pinned);
        self.configure(app_id, agreed, change).await
    }

    pub(super) async fn set_bridge(
        self: &Arc<Self>,
        request: SetBridge,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let app_id = request.app_id.clone();
        let bridge = request.bridge()?;
        let change = |app: &mut AppRecord| app.set_bridge(bridge);
        self.configure(app_id, agreed, change).await
    }

    pub(super) async fn bind_secret(
        self: &Arc<Self>,
        request: BindSecret,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        self.parts.vault.refuse_closed()?;
        let BindSecret {
            app_id,
            slot,
            vault_key_ref,
        } = request;
        let entry = match vault_key_ref {
            None => None,
            Some(key) => {
                let (id, slot) = (app_id.clone(), slot.clone());
                let entry = move |hub: &Self| {
                    let app = hub.store.get(&id).map_err(store_refusal)?;
                    hub.parts.vault.entry(&app, &slot, &key)
                };
                Some(self.blocking(entry).await?)
            }
        };
        let change = move |app: &mut AppRecord| app.bind_secret(&slot, entry);
        self.configure(app_id, agreed, change).await
    }

    pub(super) async fn bind_webhook(
        self: &Arc<Self>,
        request: BindWebhook,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        self.parts.vault.refuse_closed()?;
        let BindWebhook {
            app_id,
            hook_id,
            target,
        } = request;
        if let Some(target) = &target
            && !self.parts.waker.knows(target)
        {
            return Err(invalid("this machine has no such bot or thread to wake"));
        }
        let change = move |app: &mut AppRecord| app.bind_webhook(&hook_id, target);
        self.configure(app_id, agreed, change).await
    }
}

#[cfg(test)]
#[path = "configure_tests.rs"]
mod tests;
