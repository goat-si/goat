//! Installed apps of a phone, for `phone.listApps` and display-name `phone.openApp`.

use super::*;
use crate::app_catalog::{AppCatalog, AppLookup, same_app_name};

impl Goat2PhoneAdapter {
    /// Every app `device_id` reports. `Unimplemented` when its driver cannot list apps.
    pub async fn installed_apps(&self, device_id: &str) -> Result<AppCatalog, PhoneError> {
        if !self.use_sidecar_for(device_id).await {
            return Err(PhoneError::Unimplemented("list_apps".to_owned()));
        }
        self.sidecar.list_apps(device_id).await
    }

    /// Finds the app `query` names. A sidecar that cannot list apps may still resolve a name, and
    /// that answer counts only when it is exactly the name or ID asked for.
    pub async fn lookup_app(&self, device_id: &str, query: &str) -> Result<AppLookup, PhoneError> {
        let listed = self.installed_apps(device_id).await;
        let Err(PhoneError::Unimplemented(_)) = listed else {
            return listed.map(|catalog| catalog.lookup(query));
        };
        if !self.use_sidecar_for(device_id).await {
            return Err(PhoneError::Unimplemented("resolve_app".to_owned()));
        }
        let found = self.sidecar.resolve_app(device_id, query).await?;
        Ok(match found {
            Some(app) if app.bundle_id.eq_ignore_ascii_case(query.trim()) => AppLookup::Match {
                app,
                matched_by: "bundle_id",
            },
            Some(app) if same_app_name(&app.name, query) => AppLookup::Match {
                app,
                matched_by: "name",
            },
            Some(app) => AppLookup::NotFound(vec![app]),
            None => AppLookup::NotFound(Vec::new()),
        })
    }
}
