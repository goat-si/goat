//! Official OpenAI BYOK Images adapter (`/v1/images/generations` & `/v1/images/edits`).
//! Note: OpenAI Videos API (Sora) is permanently sunset; this adapter is image-only.

use std::time::Duration;

use base64::Engine as _;
use goat2_contracts::SecretPlaintext;
use reqwest::header::HeaderMap;
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};

use crate::download::download_media_url;
use crate::error::MediaGenError;
use crate::imaging;
use crate::inputs::AdmittedMediaInput;
use crate::providers::{
    IMAGE_JSON_MAX_BYTES, METADATA_JSON_MAX_BYTES, ProviderEndpoints, ProviderMediaOutput,
    api_http_client, bearer_header, classify_http_error, read_body_limited,
};
use crate::validate::ValidatedImageRequest;

const OPENAI_IMAGE_TIMEOUT: Duration = Duration::from_secs(180);

pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    mask: Option<&AdmittedMediaInput>,
    api_key: &SecretPlaintext,
    endpoints: &ProviderEndpoints,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let client = api_http_client(OPENAI_IMAGE_TIMEOUT)?;
    let base = endpoints.openai_base.trim_end_matches('/');

    let resp = if req.is_edit || !references.is_empty() || mask.is_some() {
        let mut form = Form::new()
            .text("model", req.model_id.clone())
            .text("prompt", req.prompt.clone())
            .text("n", "1")
            .text("output_format", req.output_format.clone());
        if req.transparent_background {
            form = form.text("background", "transparent");
        }
        if let Some(size) = &req.resolution {
            form = form.text("size", size.clone());
        }
        if let Some(quality) = &req.quality {
            form = form.text("quality", quality.clone());
        }
        for (idx, img) in references.iter().enumerate() {
            let part = Part::bytes(img.bytes.clone())
                .file_name(format!("ref_{idx}.png"))
                .mime_str(img.mime_type)
                .map_err(|e| MediaGenError::InvalidRequest(format!("Invalid MIME: {e}")))?;
            form = form.part("image[]", part);
        }
        if let Some(mask_img) = mask {
            let part = Part::bytes(mask_img.bytes.clone())
                .file_name("mask.png".to_owned())
                .mime_str(mask_img.mime_type)
                .map_err(|e| MediaGenError::InvalidRequest(format!("Invalid mask MIME: {e}")))?;
            form = form.part("mask", part);
        }
        client
            .post(format!("{base}/v1/images/edits"))
            .header("Authorization", bearer_header(api_key))
            .multipart(form)
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "OpenAI image edit request failed: {e}"
                )))
            })?
    } else {
        let mut body = json!({
            "model": req.model_id,
            "prompt": req.prompt,
            "n": 1,
            "output_format": req.output_format,
        });
        if req.transparent_background {
            body["background"] = json!("transparent");
        }
        if let Some(size) = &req.resolution {
            body["size"] = json!(size);
        }
        if let Some(quality) = &req.quality {
            body["quality"] = json!(quality);
        }
        client
            .post(format!("{base}/v1/images/generations"))
            .header("Authorization", bearer_header(api_key))
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "OpenAI image generation request failed: {e}"
                )))
            })?
    };

    let status = resp.status();
    let text = read_body_limited(
        resp,
        if status.is_success() {
            IMAGE_JSON_MAX_BYTES
        } else {
            METADATA_JSON_MAX_BYTES
        },
    )
    .await?;
    if !status.is_success() {
        return Err(classify_http_error("OpenAI", status, &text));
    }

    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| MediaGenError::Provider(format!("Invalid OpenAI JSON response: {e}")))?;
    let entry = parsed
        .get("data")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| {
            MediaGenError::Provider("OpenAI response contained no image data.".into())
        })?;

    let revised_prompt = entry
        .get("revised_prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut bytes = if let Some(b64) = entry.get("b64_json").and_then(Value::as_str) {
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| MediaGenError::Provider("OpenAI returned invalid base64 image.".into()))?
    } else if let Some(url) = entry.get("url").and_then(Value::as_str) {
        download_media_url(
            url,
            HeaderMap::new(),
            goat2_contracts::MEDIA_GENERATED_IMAGE_MAX_BYTES,
            endpoints.download_policy,
        )
        .await?
    } else {
        return Err(MediaGenError::Provider(
            "OpenAI response contained neither b64_json nor url.".into(),
        ));
    };

    // Deterministic outside-mask pixel lock for OpenAI soft-mask edits.
    if req.needs_local_mask_composite
        && let (Some(source), Some(mask_img)) = (references.first(), mask)
    {
        bytes = imaging::preserve_outside_mask(source.bytes.clone(), bytes, mask_img.bytes.clone())
            .await?;
    }

    let mime_hint = match req.output_format.as_str() {
        "webp" => "image/webp",
        "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        _ => "image/png",
    };

    Ok(ProviderMediaOutput {
        bytes,
        mime_hint: mime_hint.to_owned(),
        revised_prompt,
        duration_ms: None,
        has_audio: None,
    })
}
