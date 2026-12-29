use std::sync::Arc;

use serde_json::json;

use super::super::{DenylistPolicyGuard, PhoneGuardToggles, detect_sensitive_surface_leak};
use super::*;

const NEW_HOSTS: [&str; 2] = [
    "com.apple.ios.StoreKitUIService",
    "com.apple.PassbookUIService",
];

#[test]
fn purchase_and_payment_sheets_are_on_the_immutable_floor() {
    let mut config = ProtectedAppsConfig::default();
    let floor_only =
        DenylistPolicyGuard::default_sensitive().gated_by(Arc::new(PhoneGuardToggles::default()));
    for host in NEW_HOSTS {
        assert!(is_immutable_protected(host), "{host}");
        assert!(!config.exclude_default(host), "{host}");
        assert!(floor_only.is_denied(host), "{host}");
        let sheet = json!({ "foregroundBundle": "com.example.shop", "allBundles": [host] });
        assert!(
            detect_sensitive_surface_leak(&floor_only, &sheet).is_some(),
            "{host}"
        );
    }
}
