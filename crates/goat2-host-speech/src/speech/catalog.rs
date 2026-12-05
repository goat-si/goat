//! The model catalog shipped with the speech service.

use serde::Deserialize;

use super::models::SpeechModelEntry;

pub const DEFAULT_MODEL_ID: &str = "handy-computer/parakeet-unified-en-0.6b-gguf";

#[derive(Debug, Deserialize)]
pub struct Catalog {
    pub models: Vec<CatalogModel>,
}

#[derive(Debug, Deserialize)]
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
}

pub fn catalog() -> Result<Catalog, serde_json::Error> {
    serde_json::from_str(include_str!("catalog.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_catalog_entries_are_valid_downloads() {
        let catalog = catalog().expect("bundled catalog parses");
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
}
