//! Bekko artifact and manifest types and the validation of their names, hashes and URLs.

use std::collections::HashSet;

use goat2_memory::semantic::BEKKO_MODEL_ID;
use serde::{Deserialize, Serialize};

use super::{BEKKO_DEFAULT_REVISION, BEKKO_LICENSE, BekkoDownloadError, EMPTY_INPUT_SHA256};
use crate::http_guard::constant_time_eq;

/// One downloadable artifact within a [`BekkoModelManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BekkoArtifactSpec {
    pub filename: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
}

impl BekkoArtifactSpec {
    /// Validates filename (no traversal), HTTPS URL, 64-char lowercase hex SHA-256, and non-zero size.
    pub fn validate(&self) -> Result<(), BekkoDownloadError> {
        validate_safe_filename(&self.filename)?;
        validate_https_url(&self.url)?;
        validate_sha256_hex(&self.sha256)?;
        if self.size_bytes == 0 {
            return Err(BekkoDownloadError::InvalidManifest(format!(
                "artifact `{}` size_bytes must be greater than zero",
                self.filename
            )));
        }
        Ok(())
    }
}

/// Complete integrity manifest for a pinned revision of `hotchpotch/bekko-embedding-v1-a8m`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BekkoModelManifest {
    pub model_id: String,
    pub revision: String,
    pub license: String,
    pub artifacts: Vec<BekkoArtifactSpec>,
}

impl BekkoModelManifest {
    /// Returns the default pinned manifest for `hotchpotch/bekko-embedding-v1-a8m` at commit
    /// `c721113d59a1d91b447450324f51c4b3332c924a` (`onnx/model.onnx` + `tokenizer.json`;
    /// `NOTICE.txt` is written locally alongside the downloaded artifacts).
    pub fn default_manifest() -> Self {
        Self {
            model_id: BEKKO_MODEL_ID.to_owned(),
            revision: BEKKO_DEFAULT_REVISION.to_owned(),
            license: BEKKO_LICENSE.to_owned(),
            artifacts: vec![
                BekkoArtifactSpec {
                    filename: "model.onnx".to_owned(),
                    url: format!(
                        "https://huggingface.co/hotchpotch/bekko-embedding-v1-a8m/resolve/{BEKKO_DEFAULT_REVISION}/onnx/model.onnx"
                    ),
                    sha256: "96d8cc6199e96357b21b2fb12f6d7ffd2d4abc7b182fe94b5468fbd6dc819af7"
                        .to_owned(),
                    size_bytes: 130_099_079,
                },
                BekkoArtifactSpec {
                    filename: "tokenizer.json".to_owned(),
                    url: format!(
                        "https://huggingface.co/hotchpotch/bekko-embedding-v1-a8m/resolve/{BEKKO_DEFAULT_REVISION}/tokenizer.json"
                    ),
                    sha256: "8bd47075711f75a143d1b78e01a41cc65c1c591b00d3cfeffc23db07adce1392"
                        .to_owned(),
                    size_bytes: 34_363_442,
                },
            ],
        }
    }

    /// Validates revision token, metadata, all artifact specs, and filename uniqueness.
    pub fn validate(&self) -> Result<(), BekkoDownloadError> {
        if self.model_id.trim().is_empty() || self.model_id.len() > 200 {
            return Err(BekkoDownloadError::InvalidManifest(
                "model_id must be 1..=200 characters".to_owned(),
            ));
        }
        validate_safe_token(&self.revision, "revision", 128)?;
        if self.license.trim().is_empty() {
            return Err(BekkoDownloadError::InvalidManifest(
                "license must be non-empty".to_owned(),
            ));
        }
        if self.artifacts.is_empty() {
            return Err(BekkoDownloadError::InvalidManifest(
                "manifest must declare at least one artifact".to_owned(),
            ));
        }

        let mut seen_filenames = HashSet::new();
        for artifact in &self.artifacts {
            artifact.validate()?;
            if !seen_filenames.insert(artifact.filename.as_str()) {
                return Err(BekkoDownloadError::InvalidManifest(format!(
                    "duplicate artifact filename: {}",
                    artifact.filename
                )));
            }
        }
        Ok(())
    }

    /// Total expected byte size across all artifacts in the manifest.
    pub fn total_bytes(&self) -> u64 {
        self.artifacts
            .iter()
            .fold(0u64, |acc, a| acc.saturating_add(a.size_bytes))
    }
}

pub(super) fn validate_safe_token(
    value: &str,
    field: &str,
    max_len: usize,
) -> Result<(), BekkoDownloadError> {
    if value.is_empty() || value.len() > max_len {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "{field} must be 1..={max_len} characters"
        )));
    }
    if value == "."
        || value == ".."
        || value.contains("..")
        || value.contains('/')
        || value.contains('\\')
    {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "{field} contains disallowed path segments"
        )));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "{field} must contain only ASCII [A-Za-z0-9._-]"
        )));
    }
    Ok(())
}

fn validate_safe_filename(filename: &str) -> Result<(), BekkoDownloadError> {
    validate_safe_token(filename, "filename", 255)?;
    if filename.starts_with('.') || filename.ends_with(".part") {
        return Err(BekkoDownloadError::InvalidManifest(
            "filename must not start with '.' or end with '.part'".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_sha256_hex(sha256: &str) -> Result<(), BekkoDownloadError> {
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(BekkoDownloadError::InvalidManifest(
            "sha256 must be 64 lowercase hexadecimal characters".to_owned(),
        ));
    }
    if constant_time_eq(sha256.as_bytes(), EMPTY_INPUT_SHA256.as_bytes()) {
        return Err(BekkoDownloadError::InvalidManifest(
            "sha256 must not be the empty-input placeholder digest".to_owned(),
        ));
    }
    Ok(())
}

fn validate_https_url(raw: &str) -> Result<(), BekkoDownloadError> {
    let parsed = url::Url::parse(raw)
        .map_err(|err| BekkoDownloadError::InvalidManifest(format!("invalid url: {err}")))?;
    if parsed.scheme() != "https" {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "download URL must use https scheme (got `{}`)",
            parsed.scheme()
        )));
    }
    if parsed.host_str().is_none() {
        return Err(BekkoDownloadError::InvalidManifest(
            "download URL must include a host".to_owned(),
        ));
    }
    Ok(())
}
