//! Validation helpers for Media Studio prompts, aspect ratios, cache paths, and job transitions.

use crate::domains::media_studio::types::{MediaJobStatus, MediaStudioDomainError};

/// Maximum prompt length matching `goat2-contracts::media_gen::MEDIA_PROMPT_MAX_CHARS`.
pub const MAX_MEDIA_PROMPT_CHARS: usize = 8_192;

pub(crate) fn is_valid_job_transition(from: MediaJobStatus, to: MediaJobStatus) -> bool {
    match from {
        MediaJobStatus::Queued => matches!(
            to,
            MediaJobStatus::Running | MediaJobStatus::Failed | MediaJobStatus::Cancelled
        ),
        MediaJobStatus::Running => matches!(
            to,
            MediaJobStatus::Running
                | MediaJobStatus::Completed
                | MediaJobStatus::Failed
                | MediaJobStatus::Cancelled
        ),
        MediaJobStatus::Completed | MediaJobStatus::Failed | MediaJobStatus::Cancelled => false,
    }
}

pub(crate) fn validate_prompt(prompt: &str) -> Result<(), MediaStudioDomainError> {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return Err(MediaStudioDomainError::InvalidPrompt {
            reason: "prompt cannot be empty".into(),
        });
    }
    if trimmed.chars().count() > MAX_MEDIA_PROMPT_CHARS {
        return Err(MediaStudioDomainError::InvalidPrompt {
            reason: format!("prompt exceeds {MAX_MEDIA_PROMPT_CHARS} chars"),
        });
    }
    Ok(())
}

pub(crate) fn validate_aspect_ratio(aspect: &str) -> Result<(), MediaStudioDomainError> {
    let Some((w, h)) = aspect.split_once(':') else {
        return Err(MediaStudioDomainError::InvalidAspectRatio {
            aspect: aspect.to_owned(),
        });
    };
    let Ok(w_val) = w.parse::<u32>() else {
        return Err(MediaStudioDomainError::InvalidAspectRatio {
            aspect: aspect.to_owned(),
        });
    };
    let Ok(h_val) = h.parse::<u32>() else {
        return Err(MediaStudioDomainError::InvalidAspectRatio {
            aspect: aspect.to_owned(),
        });
    };
    if w_val == 0 || h_val == 0 || w_val > 64 || h_val > 64 {
        return Err(MediaStudioDomainError::InvalidAspectRatio {
            aspect: aspect.to_owned(),
        });
    }
    Ok(())
}

pub(crate) fn validate_cache_path(path: &str) -> Result<(), MediaStudioDomainError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(MediaStudioDomainError::InvalidCachePath {
            path: path.to_owned(),
            reason: "cache path cannot be empty or contain NUL".into(),
        });
    }
    if trimmed.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(MediaStudioDomainError::InvalidCachePath {
            path: path.to_owned(),
            reason: "cache path cannot contain parent traversal ('..')".into(),
        });
    }
    Ok(())
}
