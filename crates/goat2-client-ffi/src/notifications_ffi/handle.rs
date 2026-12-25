use std::collections::{BTreeSet, HashMap};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::notifications::{
    NotificationCoordinator, normalize_push_payload_json as core_normalize_push_payload_json,
    normalize_push_payload_map as core_normalize_push_payload_map, project_live_activity,
    project_notification_prepared,
};

use crate::core_platform_ffi::{FfiDeepLinkTarget, FfiNotificationPrivacyMode};

use super::types::{
    FfiDismissDirective, FfiIncomingNotification, FfiLiveActivityDecision, FfiLiveActivityInput,
    FfiNormalizedPushNotification, FfiNotificationActionKind, FfiNotificationDecision,
    FfiNotificationError, FfiNotificationTap, FfiPushPlatform, FfiPushRegistrationOutcome,
    FfiPushRegistrationRecord, FfiRegisterPushInput, FfiTapRouteOutcome,
};

fn lock_guard<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, FfiNotificationError> {
    mutex.lock().map_err(|_| FfiNotificationError::Poisoned)
}

fn run_contained<T>(
    f: impl FnOnce() -> Result<T, FfiNotificationError>,
) -> Result<T, FfiNotificationError> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).map_err(|_| FfiNotificationError::Internal {
        reason: "notification coordinator operation panicked".into(),
    })?
}

/// Lock-safe, panic-contained UniFFI handle for push registration, `safe_generic` lock-screen
/// privacy projection (`B-18`), local/remote deduplication, dismiss sync, and tap routing.
#[derive(uniffi::Object)]
pub struct NotificationCoordinatorHandle {
    inner: Mutex<NotificationCoordinator>,
}

#[uniffi::export]
impl NotificationCoordinatorHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(NotificationCoordinator::new()),
        })
    }

    #[uniffi::constructor]
    pub fn with_coalesce_window_ms(coalesce_window_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(NotificationCoordinator::with_coalesce_window_ms(
                coalesce_window_ms,
            )),
        })
    }

    pub fn register_push_token(
        &self,
        input: FfiRegisterPushInput,
    ) -> Result<FfiPushRegistrationOutcome, FfiNotificationError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            let (record, changed) = guard.register_push_token(input.into())?;
            Ok(FfiPushRegistrationOutcome {
                record: record.into(),
                changed,
            })
        })
    }

    pub fn rotate_push_token(
        &self,
        device_id: String,
        bundle_id: String,
        new_push_token: String,
        updated_at_ms: u64,
    ) -> Result<FfiPushRegistrationRecord, FfiNotificationError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            guard
                .rotate_push_token(&device_id, &bundle_id, &new_push_token, updated_at_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn unregister_push_token(
        &self,
        device_id: String,
        bundle_id: String,
    ) -> Result<bool, FfiNotificationError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            Ok(guard.unregister_push_token(&device_id, &bundle_id))
        })
    }

    pub fn evaluate_incoming(
        &self,
        incoming: FfiIncomingNotification,
        privacy_mode: FfiNotificationPrivacyMode,
        now_ms: u64,
    ) -> Result<FfiNotificationDecision, FfiNotificationError> {
        run_contained(|| {
            // Project and scrub payload BEFORE acquiring the coordinator lock so FullPreview
            // redaction never holds the mutex or risks lock poisoning.
            let core_incoming = incoming.into();
            let prepared = project_notification_prepared(&core_incoming, privacy_mode.into())?;
            let mut guard = lock_guard(&self.inner)?;
            Ok(guard.evaluate_prepared(prepared, now_ms).into())
        })
    }

    pub fn evaluate_dismiss(
        &self,
        directive: FfiDismissDirective,
    ) -> Result<FfiNotificationActionKind, FfiNotificationError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            let core_directive = directive.into();
            guard
                .evaluate_dismiss(&core_directive)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn route_tap_with_catalog(
        &self,
        tap: FfiNotificationTap,
        known_environment_ids: Vec<String>,
        catalog_ready: bool,
    ) -> Result<FfiTapRouteOutcome, FfiNotificationError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            let known: BTreeSet<String> = known_environment_ids.into_iter().collect();
            let core_tap = tap.into();
            guard
                .route_tap_with_catalog(&core_tap, &known, catalog_ready)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn reset_transient_state(&self) -> Result<(), FfiNotificationError> {
        run_contained(|| {
            lock_guard(&self.inner)?.reset_transient_state();
            Ok(())
        })
    }

    pub fn normalize_push_payload_json(
        &self,
        platform: Option<FfiPushPlatform>,
        payload_json: String,
    ) -> Result<FfiNormalizedPushNotification, FfiNotificationError> {
        normalize_push_payload_json(platform, payload_json)
    }

    pub fn normalize_push_payload_map(
        &self,
        platform: Option<FfiPushPlatform>,
        entries: HashMap<String, String>,
    ) -> Result<FfiNormalizedPushNotification, FfiNotificationError> {
        normalize_push_payload_map(platform, entries)
    }
}

/// Not called by an app today, so not exported.
impl NotificationCoordinatorHandle {
    pub fn get_push_registration(
        &self,
        device_id: String,
        bundle_id: String,
    ) -> Result<Option<FfiPushRegistrationRecord>, FfiNotificationError> {
        run_contained(|| {
            let guard = lock_guard(&self.inner)?;
            Ok(guard
                .registry()
                .get(&device_id, &bundle_id)
                .cloned()
                .map(Into::into))
        })
    }

    pub fn list_push_registrations_for_device(
        &self,
        device_id: String,
    ) -> Result<Vec<FfiPushRegistrationRecord>, FfiNotificationError> {
        run_contained(|| {
            let guard = lock_guard(&self.inner)?;
            Ok(guard
                .registry()
                .list_for_device(&device_id)
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn list_all_push_registrations(
        &self,
    ) -> Result<Vec<FfiPushRegistrationRecord>, FfiNotificationError> {
        run_contained(|| {
            let guard = lock_guard(&self.inner)?;
            Ok(guard
                .registry()
                .list_all()
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn evaluate_live_activity(
        &self,
        input: FfiLiveActivityInput,
        privacy_mode: FfiNotificationPrivacyMode,
    ) -> Result<FfiLiveActivityDecision, FfiNotificationError> {
        run_contained(|| {
            // Pure projection without holding the coordinator mutex.
            let core_input = input.into();
            let projected = project_live_activity(&core_input, privacy_mode.into());
            Ok(FfiLiveActivityDecision {
                action: FfiNotificationActionKind::UpdateLiveActivity,
                projected: projected.into(),
            })
        })
    }

    pub fn route_tap(
        &self,
        tap: FfiNotificationTap,
        known_environment_ids: Vec<String>,
    ) -> Result<Option<FfiDeepLinkTarget>, FfiNotificationError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            let known: BTreeSet<String> = known_environment_ids.into_iter().collect();
            let core_tap = tap.into();
            guard
                .route_tap(&core_tap, &known)
                .map(|opt| opt.map(Into::into))
                .map_err(Into::into)
        })
    }
}

/// Normalizes a raw APNs or FCM JSON push payload into one canonical route enum.
#[uniffi::export]
pub fn normalize_push_payload_json(
    platform: Option<FfiPushPlatform>,
    payload_json: String,
) -> Result<FfiNormalizedPushNotification, FfiNotificationError> {
    run_contained(|| {
        core_normalize_push_payload_json(platform.map(Into::into), &payload_json)
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Normalizes a flat string key-value push payload (e.g. FCM `RemoteMessage.data`) into one
/// canonical route enum.
#[uniffi::export]
pub fn normalize_push_payload_map(
    platform: Option<FfiPushPlatform>,
    entries: HashMap<String, String>,
) -> Result<FfiNormalizedPushNotification, FfiNotificationError> {
    run_contained(|| {
        core_normalize_push_payload_map(
            platform.map(Into::into),
            entries.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}
