//! Sync-only, panic-contained UniFFI exports for normalized model capability summaries.
//!
//! Canonical logic lives in `goat2_client_core::thread_control::model_descriptors`.

use goat2_client_core::thread_control::{
    self as core_tc, ModelCapabilitySummary, ModelEffortOption,
};

use super::{FfiThreadControlError, run_contained};

/// One selectable reasoning effort option for a model.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiModelEffortOption {
    pub id: String,
    pub label: String,
    pub is_default: bool,
}

impl From<ModelEffortOption> for FfiModelEffortOption {
    fn from(v: ModelEffortOption) -> Self {
        Self {
            id: v.id,
            label: v.label,
            is_default: v.is_default,
        }
    }
}

/// Normalized capability summary projected from a catalog model JSON object.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiModelCapabilitySummary {
    pub context_label: Option<String>,
    pub max_output_label: Option<String>,
    pub modalities: Vec<String>,
    pub has_image: bool,
    pub has_video: bool,
    pub has_audio: bool,
    pub has_pdf: bool,
    pub has_reasoning: bool,
    pub has_fast: bool,
    pub has_web_search: bool,
    pub has_multi_agent: bool,
    pub is_retiring: bool,
    pub upgrade_target_slug: Option<String>,
    pub effort_options: Vec<FfiModelEffortOption>,
    pub default_effort_id: Option<String>,
    pub has_explicit_option_descriptors: bool,
}

impl From<ModelCapabilitySummary> for FfiModelCapabilitySummary {
    fn from(v: ModelCapabilitySummary) -> Self {
        Self {
            context_label: v.context_label,
            max_output_label: v.max_output_label,
            modalities: v.modalities,
            has_image: v.has_image,
            has_video: v.has_video,
            has_audio: v.has_audio,
            has_pdf: v.has_pdf,
            has_reasoning: v.has_reasoning,
            has_fast: v.has_fast,
            has_web_search: v.has_web_search,
            has_multi_agent: v.has_multi_agent,
            is_retiring: v.is_retiring,
            upgrade_target_slug: v.upgrade_target_slug,
            effort_options: v.effort_options.into_iter().map(Into::into).collect(),
            default_effort_id: v.default_effort_id,
            has_explicit_option_descriptors: v.has_explicit_option_descriptors,
        }
    }
}

/// Project a normalized capability summary from a catalog model (or capabilities) JSON object.
#[uniffi::export]
pub fn summarize_model_capabilities(
    model_json: String,
) -> Result<FfiModelCapabilitySummary, FfiThreadControlError> {
    run_contained(|| {
        core_tc::summarize_model_capabilities_json(&model_json)
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Format a token count into a compact badge (`"1M"`, `"512K"`, `"200K"`).
#[uniffi::export]
pub fn format_context_window_tokens(tokens: Option<u64>) -> Option<String> {
    core_tc::format_context_window_tokens(tokens)
}
