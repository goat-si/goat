use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::diagnostics::{DiagnosticsCollector, redact_text};
use goat2_client_core::links::{self, ColdStartLinkBuffer, parse_deep_link};
use goat2_client_core::preferences::PreferencesStore;

use super::convert::fields_to_map;
use super::types::{
    FfiAppLink, FfiClientPreferences, FfiCorePlatformError, FfiDeepLinkTarget, FfiDiagnosticEntry,
    FfiDiagnosticField, FfiDiagnosticSeverity, FfiDispatchOutcome, FfiParsedDeepLink,
    FfiPendingNavigation,
};

fn lock_guard<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, FfiCorePlatformError> {
    mutex.lock().map_err(|_| FfiCorePlatformError::Poisoned)
}

fn run_contained<T>(
    f: impl FnOnce() -> Result<T, FfiCorePlatformError>,
) -> Result<T, FfiCorePlatformError> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).map_err(|_| FfiCorePlatformError::Internal {
        reason: "core platform operation panicked".into(),
    })?
}

/// Pure stateless deep-link parser exposed directly to Swift and Kotlin.
#[uniffi::export]
pub fn parse_deep_link_url(raw_url: String) -> Result<FfiParsedDeepLink, FfiCorePlatformError> {
    run_contained(|| {
        parse_deep_link(&raw_url)
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Checks a link to any page of the app and splits it. An error means it must not open.
#[uniffi::export]
pub fn read_app_link(raw_url: String) -> Result<FfiAppLink, FfiCorePlatformError> {
    run_contained(|| {
        links::read_app_link(&raw_url)
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Pure stateless diagnostic text redactor exposed directly to Swift and Kotlin.
#[uniffi::export]
pub fn redact_diagnostic_text(raw_text: String) -> String {
    std::panic::catch_unwind(AssertUnwindSafe(|| redact_text(&raw_text)))
        .unwrap_or_else(|_| "[REDACTED]".to_owned())
}

/// Lock-safe, panic-contained UniFFI handle for deep-link parsing and cold-start buffering.
#[derive(uniffi::Object)]
pub struct DeepLinkRouterHandle {
    inner: Mutex<ColdStartLinkBuffer>,
}

#[uniffi::export]
impl DeepLinkRouterHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(ColdStartLinkBuffer::new()),
        })
    }

    #[uniffi::constructor]
    pub fn with_capacity(max_entries: u32) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(ColdStartLinkBuffer::with_capacity(max_entries as usize)),
        })
    }

    pub fn submit_url(
        &self,
        raw_url: String,
        received_at_ms: u64,
    ) -> Result<FfiDispatchOutcome, FfiCorePlatformError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            guard
                .submit_url(&raw_url, received_at_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn submit_push_tap(
        &self,
        target: FfiDeepLinkTarget,
        received_at_ms: u64,
    ) -> Result<FfiDispatchOutcome, FfiCorePlatformError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            guard
                .submit_push_tap(target.into(), received_at_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn mark_ready(&self) -> Result<Vec<FfiPendingNavigation>, FfiCorePlatformError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            Ok(guard.mark_ready().into_iter().map(Into::into).collect())
        })
    }

    pub fn mark_not_ready(&self) -> Result<(), FfiCorePlatformError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            guard.mark_not_ready();
            Ok(())
        })
    }

    pub fn is_ready(&self) -> Result<bool, FfiCorePlatformError> {
        run_contained(|| Ok(lock_guard(&self.inner)?.is_ready()))
    }

    pub fn pending_count(&self) -> Result<u32, FfiCorePlatformError> {
        run_contained(|| Ok(lock_guard(&self.inner)?.pending_count() as u32))
    }

    pub fn clear(&self) -> Result<(), FfiCorePlatformError> {
        run_contained(|| {
            lock_guard(&self.inner)?.clear();
            Ok(())
        })
    }
}

/// Lock-safe, panic-contained UniFFI handle for typed client preferences.
#[derive(uniffi::Object)]
pub struct PreferencesStoreHandle {
    inner: Mutex<PreferencesStore>,
}

#[uniffi::export]
impl PreferencesStoreHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(PreferencesStore::new()),
        })
    }

    #[uniffi::constructor]
    pub fn from_json(raw_json: String) -> Result<Arc<Self>, FfiCorePlatformError> {
        run_contained(|| {
            let store = PreferencesStore::from_json(&raw_json)?;
            Ok(Arc::new(Self {
                inner: Mutex::new(store),
            }))
        })
    }

    pub fn snapshot(&self) -> Result<FfiClientPreferences, FfiCorePlatformError> {
        run_contained(|| Ok(lock_guard(&self.inner)?.snapshot().into()))
    }

    pub fn revision(&self) -> Result<u64, FfiCorePlatformError> {
        run_contained(|| Ok(lock_guard(&self.inner)?.revision()))
    }

    pub fn apply_patch_json(
        &self,
        patch_json: String,
    ) -> Result<FfiClientPreferences, FfiCorePlatformError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            guard
                .apply_patch_json(&patch_json)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn to_json(&self) -> Result<String, FfiCorePlatformError> {
        run_contained(|| lock_guard(&self.inner)?.to_json().map_err(Into::into))
    }

    pub fn reset_defaults(&self) -> Result<FfiClientPreferences, FfiCorePlatformError> {
        run_contained(|| Ok(lock_guard(&self.inner)?.reset_defaults().into()))
    }
}

/// Lock-safe, panic-contained UniFFI handle for redacted ring-buffer client diagnostics.
#[derive(uniffi::Object)]
pub struct DiagnosticsCollectorHandle {
    inner: Mutex<DiagnosticsCollector>,
}

#[uniffi::export]
impl DiagnosticsCollectorHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(DiagnosticsCollector::new()),
        })
    }

    #[uniffi::constructor]
    pub fn with_capacity(max_entries: u32) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(DiagnosticsCollector::with_capacity(max_entries as usize)),
        })
    }

    pub fn record(
        &self,
        timestamp_ms: u64,
        severity: FfiDiagnosticSeverity,
        component: String,
        message: String,
        fields: Vec<FfiDiagnosticField>,
    ) -> Result<FfiDiagnosticEntry, FfiCorePlatformError> {
        run_contained(|| {
            // Scrub and bound input BEFORE acquiring the ring-buffer lock.
            let prepared = DiagnosticsCollector::prepare_record(
                timestamp_ms,
                severity.into(),
                &component,
                &message,
                fields_to_map(fields),
            );
            let mut guard = lock_guard(&self.inner)?;
            Ok(guard.push_prepared(prepared).into())
        })
    }

    pub fn record_startup_metric(
        &self,
        phase: String,
        elapsed_ms: u64,
        recorded_at_ms: u64,
    ) -> Result<(), FfiCorePlatformError> {
        run_contained(|| {
            let mut guard = lock_guard(&self.inner)?;
            guard.record_startup_metric(&phase, elapsed_ms, recorded_at_ms);
            Ok(())
        })
    }

    pub fn entries(&self) -> Result<Vec<FfiDiagnosticEntry>, FfiCorePlatformError> {
        run_contained(|| {
            let guard = lock_guard(&self.inner)?;
            Ok(guard.entries().into_iter().map(Into::into).collect())
        })
    }

    pub fn dropped_count(&self) -> Result<u64, FfiCorePlatformError> {
        run_contained(|| Ok(lock_guard(&self.inner)?.dropped_count()))
    }

    pub fn export_support_bundle_json(
        &self,
        app_version: String,
        platform: String,
        exported_at_ms: u64,
    ) -> Result<String, FfiCorePlatformError> {
        run_contained(|| {
            let guard = lock_guard(&self.inner)?;
            guard
                .export_support_bundle_json(&app_version, &platform, exported_at_ms)
                .map_err(Into::into)
        })
    }

    pub fn clear(&self) -> Result<(), FfiCorePlatformError> {
        run_contained(|| {
            lock_guard(&self.inner)?.clear();
            Ok(())
        })
    }
}
