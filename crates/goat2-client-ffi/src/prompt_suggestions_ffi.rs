//! UniFFI bindings for [`goat2_client_core::prompt_suggestions`] (Issue #7117).

use std::sync::Mutex;

use goat2_client_core::prompt_suggestions::{
    PROMPT_SUGGESTION_MAX_UTF16, PromptSuggestionApplyResult, PromptSuggestionKey,
    PromptSuggestionRecord, PromptSuggestionStore, prompt_suggestion_text_fits as core_text_fits,
};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPromptSuggestion {
    pub text: String,
    pub source_run_id: String,
    pub generated_at: String,
}

impl From<PromptSuggestionRecord> for FfiPromptSuggestion {
    fn from(value: PromptSuggestionRecord) -> Self {
        Self {
            text: value.text,
            source_run_id: value.source_run_id,
            generated_at: value.generated_at,
        }
    }
}

impl From<FfiPromptSuggestion> for PromptSuggestionRecord {
    fn from(value: FfiPromptSuggestion) -> Self {
        Self {
            text: value.text,
            source_run_id: value.source_run_id,
            generated_at: value.generated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPromptSuggestionKey {
    pub environment_id: String,
    pub thread_id: String,
}

impl From<PromptSuggestionKey> for FfiPromptSuggestionKey {
    fn from(value: PromptSuggestionKey) -> Self {
        Self {
            environment_id: value.environment_id,
            thread_id: value.thread_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPromptSuggestionApplyResult {
    pub changed: bool,
    pub key: Option<FfiPromptSuggestionKey>,
    pub suggestion: Option<FfiPromptSuggestion>,
}

impl From<PromptSuggestionApplyResult> for FfiPromptSuggestionApplyResult {
    fn from(value: PromptSuggestionApplyResult) -> Self {
        Self {
            changed: value.changed,
            key: value.key.map(Into::into),
            suggestion: value.suggestion.map(Into::into),
        }
    }
}

/// Validates whether `text` fits the `PromptSuggestion` wire bound (1..=160 UTF-16 units, single line).
#[uniffi::export]
pub fn prompt_suggestion_text_fits(text: String) -> bool {
    core_text_fits(&text)
}

/// Maximum UTF-16 code units allowed in a `PromptSuggestion` (`160`).
#[uniffi::export]
pub fn prompt_suggestion_max_utf16() -> u32 {
    PROMPT_SUGGESTION_MAX_UTF16 as u32
}

/// Thread-safe UniFFI handle wrapping [`PromptSuggestionStore`].
#[derive(uniffi::Object)]
pub struct PromptSuggestionStoreHandle {
    inner: Mutex<PromptSuggestionStore>,
}

#[uniffi::export]
impl PromptSuggestionStoreHandle {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(PromptSuggestionStore::new()),
        }
    }

    pub fn get(&self, environment_id: String, thread_id: String) -> Option<FfiPromptSuggestion> {
        let guard = self.inner.lock().ok()?;
        guard
            .get(&environment_id, &thread_id)
            .cloned()
            .map(Into::into)
    }

    pub fn update(
        &self,
        environment_id: String,
        thread_id: String,
        suggestion: Option<FfiPromptSuggestion>,
    ) -> FfiPromptSuggestionApplyResult {
        let Ok(mut guard) = self.inner.lock() else {
            return FfiPromptSuggestionApplyResult {
                changed: false,
                key: None,
                suggestion: None,
            };
        };
        guard
            .update(&environment_id, &thread_id, suggestion.map(Into::into))
            .into()
    }

    pub fn dismiss(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> FfiPromptSuggestionApplyResult {
        let Ok(mut guard) = self.inner.lock() else {
            return FfiPromptSuggestionApplyResult {
                changed: false,
                key: None,
                suggestion: None,
            };
        };
        guard.dismiss(&environment_id, &thread_id).into()
    }

    pub fn clear_thread(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> FfiPromptSuggestionApplyResult {
        let Ok(mut guard) = self.inner.lock() else {
            return FfiPromptSuggestionApplyResult {
                changed: false,
                key: None,
                suggestion: None,
            };
        };
        guard.clear_thread(&environment_id, &thread_id).into()
    }

    pub fn clear_environment(&self, environment_id: String) -> Vec<FfiPromptSuggestionKey> {
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        guard
            .clear_environment(&environment_id)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub fn apply_frame_json(
        &self,
        transport_environment_id: String,
        frame_json: String,
    ) -> FfiPromptSuggestionApplyResult {
        let Ok(mut guard) = self.inner.lock() else {
            return FfiPromptSuggestionApplyResult {
                changed: false,
                key: None,
                suggestion: None,
            };
        };
        guard
            .apply_frame_json(&transport_environment_id, &frame_json)
            .into()
    }

    pub fn reset(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.reset();
        }
    }
}

impl Default for PromptSuggestionStoreHandle {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_suggestion_ffi_round_trip_and_dismissal() {
        assert_eq!(prompt_suggestion_max_utf16(), 160);
        assert!(prompt_suggestion_text_fits("Ship it".into()));
        assert!(!prompt_suggestion_text_fits("bad\nline".into()));

        let store = PromptSuggestionStoreHandle::new();
        let frame = r#"{"type":"prompt_suggestion","threadId":"t1","suggestion":{"text":"Run tests","sourceRunId":"r1","generatedAt":"2026-12-20T00:00:00Z"}}"#;
        let res = store.apply_frame_json("env-1".into(), frame.into());
        assert!(res.changed);
        assert_eq!(
            store.get("env-1".into(), "t1".into()).map(|s| s.text),
            Some("Run tests".to_owned())
        );

        assert!(store.dismiss("env-1".into(), "t1".into()).changed);
        assert!(store.get("env-1".into(), "t1".into()).is_none());
        assert!(!store.apply_frame_json("env-1".into(), frame.into()).changed);

        let cleared = store.clear_environment("env-1".into());
        assert!(cleared.is_empty());
        // After environment clear, r1 is no longer dismissed.
        assert!(store.apply_frame_json("env-1".into(), frame.into()).changed);
    }
}
