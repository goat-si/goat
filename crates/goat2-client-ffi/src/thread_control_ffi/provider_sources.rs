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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_provider_source_round_trip() {
        let sources = vec![
            FfiProviderModelSource {
                id: "opencodex".to_owned(),
                label: "OpenCodex".to_owned(),
                status: None,
                remaining_percent: Some(90),
                available: true,
            },
            FfiProviderModelSource {
                id: "aside-free".to_owned(),
                label: "Aside Free".to_owned(),
                status: None,
                remaining_percent: Some(100),
                available: true,
            },
        ];
        let models = vec![
            FfiProviderSourceModelRef {
                id: "opencodex/gpt-5.4".to_owned(),
                sub_provider: Some("OpenCodex".to_owned()),
            },
            FfiProviderSourceModelRef {
                id: "aside/normal".to_owned(),
                sub_provider: Some("Aside Free".to_owned()),
            },
        ];
        let out = provider_source_resolve_and_filter(
            sources.clone(),
            models.clone(),
            Some("opencodex/gpt-5.4".to_owned()),
            Some("aside-free".to_owned()),
        )
        .expect("resolve and filter");
        assert_eq!(
            out.active_source.as_ref().map(|s| s.id.as_str()),
            Some("aside-free")
        );
        assert_eq!(out.visible_model_ids, vec!["aside/normal"]);

        let owner =
            provider_source_for_model(sources, models[0].clone()).expect("source for model");
        assert_eq!(owner.as_ref().map(|s| s.id.as_str()), Some("opencodex"));

        assert_eq!(
            provider_source_brand_driver("aside-free".to_owned(), "Aside Free".to_owned())
                .expect("brand"),
            Some("aside".to_owned())
        );
    }
}
