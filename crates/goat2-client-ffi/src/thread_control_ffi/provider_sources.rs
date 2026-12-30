//! Sync-only, panic-contained UniFFI exports for multi-source provider grouping and filtering.
//!
//! Canonical logic lives in `goat2_client_core::thread_control::provider_sources`.

use goat2_client_core::thread_control::{
    self as core_tc, ProviderModelSourceRecord, ProviderSourceModelRef,
};

use super::{FfiThreadControlError, run_contained};

/// Connected upstream model source advertised by a multi-source runtime (e.g., Aside).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProviderModelSource {
    pub id: String,
    pub label: String,
    #[uniffi(default = None)]
    pub status: Option<String>,
    #[uniffi(default = None)]
    pub remaining_percent: Option<u8>,
    pub available: bool,
}

impl From<FfiProviderModelSource> for ProviderModelSourceRecord {
    fn from(v: FfiProviderModelSource) -> Self {
        Self {
            id: v.id,
            label: v.label,
            status: v.status,
            remaining_percent: v.remaining_percent,
            available: v.available,
        }
    }
}

impl From<ProviderModelSourceRecord> for FfiProviderModelSource {
    fn from(v: ProviderModelSourceRecord) -> Self {
        Self {
            id: v.id,
            label: v.label,
            status: v.status,
            remaining_percent: v.remaining_percent,
            available: v.available,
        }
    }
}

/// Minimal model descriptor passed across UniFFI for provider-source matching and filtering.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProviderSourceModelRef {
    pub id: String,
    #[uniffi(default = None)]
    pub sub_provider: Option<String>,
}

impl From<FfiProviderSourceModelRef> for ProviderSourceModelRef {
    fn from(v: FfiProviderSourceModelRef) -> Self {
        Self {
            id: v.id,
            sub_provider: v.sub_provider,
        }
    }
}

/// Resolved active provider source and the visible model IDs belonging to it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProviderSourceSelection {
    pub active_source: Option<FfiProviderModelSource>,
    pub visible_model_ids: Vec<String>,
}

/// Resolve the active upstream provider source and filter visible models for a multi-source tab.
#[uniffi::export]
pub fn provider_source_resolve_and_filter(
    sources: Vec<FfiProviderModelSource>,
    models: Vec<FfiProviderSourceModelRef>,
    selected_model_id: Option<String>,
    selected_source_id: Option<String>,
) -> Result<FfiProviderSourceSelection, FfiThreadControlError> {
    run_contained(|| {
        let core_sources: Vec<ProviderModelSourceRecord> =
            sources.into_iter().map(Into::into).collect();
        let core_models: Vec<ProviderSourceModelRef> = models.into_iter().map(Into::into).collect();
        let selection = core_tc::filter_models_for_provider_source(
            &core_sources,
            &core_models,
            selected_model_id.as_deref(),
            selected_source_id.as_deref(),
        );
        Ok(FfiProviderSourceSelection {
            active_source: selection.active_source.map(Into::into),
            visible_model_ids: selection.visible_model_ids,
        })
    })
}

/// Find the upstream provider source that owns `model`, or `None` if no source matches.
#[uniffi::export]
pub fn provider_source_for_model(
    sources: Vec<FfiProviderModelSource>,
    model: FfiProviderSourceModelRef,
) -> Result<Option<FfiProviderModelSource>, FfiThreadControlError> {
    run_contained(|| {
        let core_sources: Vec<ProviderModelSourceRecord> =
            sources.into_iter().map(Into::into).collect();
        let normalized = core_tc::normalize_provider_sources(&core_sources);
        let core_model: ProviderSourceModelRef = model.into();
        Ok(core_tc::source_for_model(&normalized, &core_model).map(Into::into))
    })
}

/// Map a known upstream source id/label to an official GOAT 2 brand driver identifier.
#[uniffi::export]
pub fn provider_source_brand_driver(
    source_id: String,
    source_label: String,
) -> Result<Option<String>, FfiThreadControlError> {
    run_contained(|| {
        Ok(core_tc::provider_source_brand_driver(&source_id, &source_label).map(str::to_owned))
    })
}
