//! Output persistence and library metadata.
use super::*;
use crate::inputs::sha256_hex;
use crate::save_path::{validate_output_path, write_output};
use goat2_contracts::{CompactMediaGenRef, MediaLibraryItem, MediaLibraryOrigin};
use std::collections::BTreeMap;

/// Generation options recorded on the result and the library item.
#[derive(Debug, Clone, Default)]
pub(super) struct OutputOptions {
    pub aspect_ratio: Option<String>,
    /// Output tier or pixel size sent to the provider.
    pub resolution: Option<String>,
    /// Rendering effort sent to the provider.
    pub quality: Option<String>,
}

impl OutputOptions {
    pub(super) fn image(req: &crate::validate::ValidatedImageRequest) -> Self {
        Self {
            aspect_ratio: req.aspect_ratio.clone(),
            resolution: req.resolution.clone(),
            quality: req.quality.clone(),
        }
    }

    pub(super) fn video(req: &crate::validate::ValidatedVideoRequest) -> Self {
        Self {
            aspect_ratio: req.aspect_ratio.clone(),
            resolution: req.resolution.clone(),
            quality: None,
        }
    }
}

/// File format of a generated image read from its bytes (`png`, `jpeg`, `webp`, ...).
fn image_format_from_mime(mime_type: &str) -> Option<String> {
    mime_type.strip_prefix("image/").map(str::to_owned)
}

fn format_utc_timestamp(milliseconds: u64) -> String {
    let seconds = (milliseconds / 1000).min(i64::MAX as u64) as i64;
    let z = seconds / 86400 + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    let time = seconds % 86400;
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

impl MediaGenService {
    /// Save an already-generated thread media blob (`attachment_id`) to a validated `output_path`.
    pub fn save_output_to_path(
        &self,
        ctx: &MediaExecutionContext,
        attachment_id: &str,
        raw_output_path: &str,
    ) -> Result<MediaSaveOutputResult, MediaGenError> {
        let thread_id = ctx.thread_id.as_ref().ok_or_else(|| {
            MediaGenError::InvalidRequest(
                "Studio outputs cannot be saved through this route.".into(),
            )
        })?;
        validate_thread_id(thread_id)?;
        let policy = self.save_policy(ctx);
        let dest = validate_output_path(raw_output_path, &policy)?;
        let bytes = self
            .assets
            .read_generated_media_blob(thread_id, attachment_id)
            .map_err(|_| MediaGenError::Storage("Generated media blob was not found.".into()))?;
        let (size_bytes, sha256) = write_output(
            &dest,
            &bytes,
            ctx.workspace_root.as_deref(),
            ctx.fenced.as_ref(),
        )?;
        Ok(MediaSaveOutputResult {
            saved_path: dest.display().to_string(),
            size_bytes,
            sha256,
        })
    }

    pub(super) fn save_policy(&self, ctx: &MediaExecutionContext) -> SavePathPolicy {
        SavePathPolicy {
            workspace_root: ctx.workspace_root.clone(),
            data_dir: Some(self.data_dir.clone()),
            runtime_mode: ctx.runtime_mode.clone(),
            is_plan_mode: ctx.is_plan_mode,
            is_phone_caller: ctx.is_phone_caller,
            fenced: ctx.fenced.clone(),
        }
    }

    pub(super) fn input_roots(&self, ctx: &MediaExecutionContext) -> InputRoots {
        let thread_blobs_dir = ctx.thread_id.as_ref().and_then(|thread_id| {
            validate_thread_id(thread_id).ok().map(|_| {
                self.data_dir
                    .join("threads")
                    .join(thread_id.as_str())
                    .join("blobs")
            })
        });
        InputRoots {
            workspace_root: ctx.thread_id.as_ref().and(ctx.workspace_root.clone()),
            thread_blobs_dir,
            data_dir: Some(self.data_dir.clone()),
            fenced: ctx.fenced.clone(),
        }
    }

    // discipline-allow: suppression-reason private persistence helper packs validated result metadata fields
    #[allow(clippy::too_many_arguments)]
    pub(super) fn persist_output(
        &self,
        ctx: &MediaExecutionContext,
        kind: MediaKind,
        operation: MediaOperation,
        provider: &str,
        model: &str,
        prompt: &str,
        options: OutputOptions,
        reference_count: u32,
        keyframe_count: u32,
        transparent_background: Option<bool>,
        output_path: Option<&std::path::Path>,
        source_path: Option<&str>,
        output: crate::providers::ProviderMediaOutput,
    ) -> Result<MediaGenerationResult, MediaGenError> {
        let OutputOptions {
            aspect_ratio,
            resolution,
            quality,
        } = options;
        let job_id = format!("mg_{}", uuid::Uuid::new_v4().simple());
        let library_id = format!("ml_{}", uuid::Uuid::new_v4().simple());
        let mime_type = goat2_host_assets::assets::sniff_media_mime(&output.bytes)
            .ok_or_else(|| MediaGenError::Storage("Unsupported output type.".into()))?;
        let ext = crate::library::extension(mime_type)
            .ok_or_else(|| MediaGenError::Storage("Unsupported output type.".into()))?;
        let library = crate::library::MediaLibrary::new(&self.data_dir);
        let (attachment_id, blob_path, input_path) = if let Some(thread_id) = &ctx.thread_id {
            let attachment_id = format!("media-{}", uuid::Uuid::new_v4().simple());
            let (_, blob) = self
                .assets
                .put_generated_media_blob(thread_id, &attachment_id, &output.bytes)
                .map_err(|e| {
                    MediaGenError::Storage(format!("Failed to persist media blob: {e}"))
                })?;
            let root =
                std::fs::canonicalize(&self.data_dir).unwrap_or_else(|_| self.data_dir.clone());
            let path = root
                .join("threads")
                .join(thread_id.as_str())
                .join(&blob.path);
            (attachment_id, blob.path, path)
        } else {
            let library = library
                .as_ref()
                .map_err(|e| MediaGenError::Storage(e.to_string()))?;
            let path = library.write_blob(&library_id, ext, &output.bytes)?;
            let relative = format!("media-gen/library/blobs/{library_id}.{ext}");
            (library_id.clone(), relative, path)
        };

        let (width, height) = if kind == MediaKind::Image {
            match imaging::image_dimensions(&output.bytes) {
                Some((w, h)) => (Some(w), Some(h)),
                None => (None, None),
            }
        } else {
            (None, None)
        };

        let saved_path = match output_path {
            Some(dest) => {
                write_output(
                    dest,
                    &output.bytes,
                    ctx.workspace_root.as_deref(),
                    ctx.fenced.as_ref(),
                )?;
                Some(dest.display().to_string())
            }
            None => None,
        };

        let output_format = if kind == MediaKind::Image {
            image_format_from_mime(mime_type)
        } else {
            None
        };
        let sha256 = sha256_hex(&output.bytes);
        let size_bytes = output.bytes.len() as u64;
        let compact_prompt: String = prompt.chars().take(400).collect();
        let compact_revised = output
            .revised_prompt
            .as_deref()
            .map(|r| r.chars().take(400).collect::<String>());

        let media_gen = CompactMediaGenRef {
            job_id: Some(job_id.clone()),
            kind: kind.clone(),
            operation: Some(operation.clone()),
            provider: Some(provider.to_owned()),
            model: Some(model.to_owned()),
            attachment_id: Some(attachment_id.clone()),
            saved_path: saved_path.clone(),
            mime_type: Some(mime_type.to_owned()),
            width: width.map(Into::into),
            height: height.map(Into::into),
            duration_ms: output.duration_ms.map(Into::into),
            sha256: Some(sha256.clone()),
            prompt: Some(compact_prompt),
            revised_prompt: compact_revised,
            aspect_ratio: aspect_ratio.clone(),
            reference_count: Some(reference_count.into()),
            keyframe_count: Some(keyframe_count.into()),
            status: Some("completed".to_owned()),
            extra: BTreeMap::new(),
        };

        let created_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let timestamp = format_utc_timestamp(created_at_ms);
        let item = MediaLibraryItem {
            id: library_id.clone(),
            kind: kind.clone(),
            operation: operation.clone(),
            origin: if ctx.thread_id.is_some() {
                MediaLibraryOrigin::Thread
            } else {
                MediaLibraryOrigin::Studio
            },
            provider: provider.to_owned(),
            model: model.to_owned(),
            prompt: prompt.to_owned(),
            revised_prompt: output.revised_prompt.clone(),
            aspect_ratio: aspect_ratio.clone(),
            width,
            height,
            duration_ms: output.duration_ms,
            has_audio: output.has_audio,
            resolution: resolution.clone(),
            quality: quality.clone(),
            output_format: output_format.clone(),
            transparent_background,
            mime_type: mime_type.to_owned(),
            size_bytes,
            sha256: sha256.clone(),
            created_at_ms,
            saved: false,
            thread_id: ctx.thread_id.as_ref().map(|t| t.as_str().to_owned()),
            attachment_id: ctx.thread_id.as_ref().map(|_| attachment_id.clone()),
            source_item_id: None,
            input_path: input_path.to_string_lossy().into_owned(),
            file_name: format!("goat-{}-{}.{}", kind.as_str(), timestamp, ext),
            url: None,
            thumb_url: None,
            urls_expire_at_ms: None,
        };
        let library_item_id = match library.and_then(|lib| lib.record(item, source_path)) {
            Ok(item) => Some(item.id),
            // A studio output lives only in the library: without its record nobody can see it, so
            // the request fails (the caller may retry). A chat output still has its thread copy.
            Err(err) if ctx.thread_id.is_none() => {
                tracing::warn!(error = %err, "Failed to record studio media in library");
                // `record` errs only while the item is not in the index, so the file written for it
                // above is reachable from nowhere: remove it. A retry stores the kept output again.
                if let Err(remove) = std::fs::remove_file(&input_path) {
                    tracing::warn!(error = %remove, "Failed to remove unrecorded studio media");
                }
                return Err(MediaGenError::Storage(
                    "The generated media could not be added to the library.".into(),
                ));
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to record generated media in library");
                None
            }
        };
        Ok(MediaGenerationResult {
            job_id,
            kind,
            operation,
            provider: provider.to_owned(),
            model: model.to_owned(),
            attachment_id,
            blob_path,
            saved_path,
            mime_type: mime_type.to_owned(),
            size_bytes,
            width,
            height,
            duration_ms: output.duration_ms,
            sha256,
            prompt: prompt.to_owned(),
            revised_prompt: output.revised_prompt,
            aspect_ratio,
            reference_count,
            keyframe_count,
            has_audio: output.has_audio,
            transparent_background,
            resolution,
            quality,
            output_format,
            media_gen,
            library_item_id,
        })
    }
}
