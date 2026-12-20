//! The model catalog shipped with the speech service.

use serde::{Deserialize, Serialize};

use super::models::SpeechModelEntry;

pub const DEFAULT_MODEL_ID: &str = "handy-computer/parakeet-unified-en-0.6b-gguf";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub models: Vec<CatalogModel>,
    #[serde(default)]
    pub api_models: Vec<ApiTranscriptionModel>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub description: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
    pub languages: Vec<String>,
    pub recommended: bool,
    pub supports_streaming: bool,
    #[serde(default)]
    pub supports_language_detection: bool,
    #[serde(default)]
    pub supports_translation: bool,
    /// Minimum native speech engine version (`major.minor.patch`) required to load this model.
    #[serde(default)]
    pub min_engine_version: Option<String>,
    /// True when this entry is hidden from the default catalog unless explicitly opted in.
    #[serde(default)]
    pub opt_in: bool,
}

/// Opt-in metadata for cloud/API transcription models, kept strictly separate from local GGUF
/// downloads so download/selection actions never treat an API model as a local file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiTranscriptionModel {
    pub id: String,
    pub provider: String,
    pub model: String,
    pub name: String,
    pub description: String,
    pub languages: Vec<String>,
    pub supports_streaming: bool,
    #[serde(default = "default_true")]
    pub opt_in: bool,
}

fn default_true() -> bool {
    true
}

/// Parses the leading `major.minor.patch` numeric triple, stripping pre-release/post suffixes
/// (matching `worker::native::base_version`). Returns `None` on malformed strings.
fn parse_semver_triple(version: &str) -> Option<(u32, u32, u32)> {
    let trimmed = version.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch_raw = parts.next()?;
    let patch_digits = patch_raw.split(['-', '+']).next().unwrap_or(patch_raw);
    if patch_digits.is_empty() || !patch_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let patch = patch_digits.parse::<u32>().ok()?;
    Some((major, minor, patch))
}

/// Returns true iff `current` and `required` both parse as `major.minor.patch` versions and
/// `current >= required`. Fails closed (`false`) on malformed version strings.
pub fn engine_meets_min(current: &str, required: &str) -> bool {
    matches!(
        (parse_semver_triple(current), parse_semver_triple(required)),
        (Some(cur), Some(req)) if cur >= req
    )
}

impl CatalogModel {
    pub fn download_entry(&self) -> SpeechModelEntry {
        // GOAT 1 SpeechModelStore.ts:298 constructs this Hugging Face URL.
        SpeechModelEntry {
            id: self.id.clone(),
            name: self.name.clone(),
            filename: self.filename.clone(),
            url: format!(
                "https://huggingface.co/{}/resolve/{}/{}",
                self.id, self.revision, self.filename
            ),
            sha256: self.sha256.clone(),
            size_bytes: self.size,
            description: self.description.clone(),
        }
    }

    /// True when the model has no `min_engine_version` requirement or `engine_version` meets it.
    pub fn compatible_with_engine(&self, engine_version: &str) -> bool {
        self.min_engine_version
            .as_deref()
            .is_none_or(|min| engine_meets_min(engine_version, min))
    }
}

impl Catalog {
    /// Local downloadable models visible for `engine_version`. When `include_opt_in` is false,
    /// opt-in entries and entries requiring a newer engine are excluded.
    pub fn visible_models(&self, engine_version: &str, include_opt_in: bool) -> Vec<&CatalogModel> {
        self.models
            .iter()
            .filter(|model| {
                include_opt_in || (!model.opt_in && model.compatible_with_engine(engine_version))
            })
            .collect()
    }

    /// Opt-in cloud/API transcription metadata entries.
    pub fn opt_in_api_models(&self) -> &[ApiTranscriptionModel] {
        &self.api_models
    }
}

pub fn catalog() -> Result<Catalog, serde_json::Error> {
    serde_json::from_str(include_str!("catalog.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::worker::native::ENGINE_VERSION;

    #[test]
    fn bundled_catalog_entries_are_valid_downloads() {
        let catalog = catalog().expect("bundled catalog parses");
        assert_eq!(catalog.models[0].id, DEFAULT_MODEL_ID);
        assert!(
            catalog
                .models
                .iter()
                .any(|model| model.id == DEFAULT_MODEL_ID)
        );
        let manifest = super::super::models::SpeechModelManifest {
            version: 1,
            models: catalog
                .models
                .iter()
                .map(CatalogModel::download_entry)
                .collect(),
        };
        manifest.validate().expect("catalog entries validate");
    }

    #[test]
    fn engine_semver_comparison_is_numeric_and_fails_closed() {
        assert!(engine_meets_min("0.4.1", "0.4.1"));
        assert!(engine_meets_min("0.4.1.post3", "0.4.1"));
        assert!(engine_meets_min("0.10.0", "0.6.0"));
        assert!(engine_meets_min("1.0.0-rc1", "0.6.0"));
        assert!(!engine_meets_min("0.4.1", "0.6.0"));
        assert!(!engine_meets_min("0.4.1", "invalid"));
        assert!(!engine_meets_min("", "0.4.1"));
        assert!(!engine_meets_min("0.4", "0.4.0"));
    }

    #[test]
    fn default_catalog_exposes_compatible_models_and_hides_opt_in_newer_engine_entries() {
        let cat = catalog().expect("bundled catalog parses");
        let default_visible = cat.visible_models(ENGINE_VERSION, false);
        assert!(
            default_visible
                .iter()
                .any(|m| m.id == "handy-computer/moonshine-tiny-ja-gguf"),
            "0.4.1-compatible lightweight multilingual model is visible by default"
        );
        assert!(
            !default_visible
                .iter()
                .any(|m| m.id == "handy-computer/cohere-transcribe-2.0-nano-gguf"),
            "0.6.0 opt-in model stays hidden on 0.4.1 default catalog"
        );

        let opt_in_visible = cat.visible_models(ENGINE_VERSION, true);
        let cohere_nano = opt_in_visible
            .iter()
            .find(|m| m.id == "handy-computer/cohere-transcribe-2.0-nano-gguf")
            .expect("opt-in catalog includes Cohere Transcribe 2 Nano");
        assert!(cohere_nano.opt_in);
        assert_eq!(cohere_nano.min_engine_version.as_deref(), Some("0.6.0"));
        assert!(!cohere_nano.compatible_with_engine("0.4.1"));
        assert!(cohere_nano.compatible_with_engine("0.6.0"));

        let api_models = cat.opt_in_api_models();
        assert!(
            api_models
                .iter()
                .any(|m| m.id == "openai/gpt-4o-mini-transcribe" && m.opt_in)
        );
        assert!(
            api_models
                .iter()
                .all(|api| !cat.models.iter().any(|local| local.id == api.id)),
            "API transcription metadata IDs never collide with local downloadable GGUF entries"
        );
    }
}
