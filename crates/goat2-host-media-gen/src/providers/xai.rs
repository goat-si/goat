//! Official xAI BYOK adapter (`grok-imagine-image*` JSON-only edits & `grok-imagine-video-1.5*`).

use std::time::{Duration, Instant};

use base64::Engine as _;
use goat2_contracts::SecretPlaintext;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};

use crate::download::download_media_url;
use crate::error::MediaGenError;
use crate::imaging;
use crate::inputs::AdmittedMediaInput;
use crate::providers::{
    IMAGE_JSON_MAX_BYTES, METADATA_JSON_MAX_BYTES, ProviderEndpoints, ProviderMediaOutput,
    api_http_client, bearer_header, classify_http_error, data_url, read_body_limited,
};
use crate::validate::{ValidatedImageRequest, ValidatedVideoRequest};

const XAI_IMAGE_TIMEOUT: Duration = Duration::from_secs(120);
const XAI_POLL_REQ_TIMEOUT: Duration = Duration::from_secs(45);
const XAI_REF_MAX_BYTES: usize = 400 * 1024;
const XAI_REF_MAX_EDGE: u32 = 768;

pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    api_key: &SecretPlaintext,
    endpoints: &ProviderEndpoints,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let client = api_http_client(XAI_IMAGE_TIMEOUT)?;
    let base = endpoints.xai_base.trim_end_matches('/');

    let (endpoint, mut body) = if req.is_edit || !references.is_empty() {
        let mut encoded_refs = Vec::with_capacity(references.len());
        for img in references {
            let (compressed, mime) = imaging::compress_reference_image(
                &img.bytes,
                img.mime_type,
                XAI_REF_MAX_BYTES,
                XAI_REF_MAX_EDGE,
            )?;
            encoded_refs.push(json!({ "url": data_url(mime, &compressed) }));
        }
        (
            format!("{base}/v1/images/edits"),
            json!({
                "model": req.model_id,
                "prompt": req.prompt,
                "images": encoded_refs,
                "n": 1,
                "response_format": "b64_json",
            }),
        )
    } else {
        (
            format!("{base}/v1/images/generations"),
            json!({
                "model": req.model_id,
                "prompt": req.prompt,
                "n": 1,
                "response_format": "b64_json",
            }),
        )
    };

    if let Some(ar) = &req.aspect_ratio {
        body["aspect_ratio"] = json!(ar);
    }
    if let Some(res) = &req.resolution {
        body["resolution"] = json!(res);
    }
    if let Some(quality) = &req.quality {
        body["quality"] = json!(quality);
    }

    let resp = client
        .post(&endpoint)
        .header("Authorization", bearer_header(api_key))
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                "xAI image request failed: {e}"
            )))
        })?;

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
        return Err(classify_http_error("xAI", status, &text));
    }

    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| MediaGenError::Provider(format!("Invalid xAI JSON response: {e}")))?;
    let entry = parsed
        .get("data")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| MediaGenError::Provider("xAI image response contained no data.".into()))?;
    let revised_prompt = entry
        .get("revised_prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let bytes = if let Some(b64) = entry.get("b64_json").and_then(Value::as_str) {
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| MediaGenError::Provider("xAI returned invalid base64 image.".into()))?
    } else if let Some(url) = entry.get("url").and_then(Value::as_str) {
        reject_url_with_api_key(url)?;
        download_media_url(
            url,
            HeaderMap::new(),
            goat2_contracts::MEDIA_GENERATED_IMAGE_MAX_BYTES,
            endpoints.download_policy,
        )
        .await?
    } else {
        return Err(MediaGenError::Provider(
            "xAI image response contained neither b64_json nor url.".into(),
        ));
    };

    Ok(ProviderMediaOutput {
        bytes,
        mime_hint: "image/png".to_owned(),
        revised_prompt,
        duration_ms: None,
        has_audio: None,
    })
}

// discipline-allow: suppression-reason internal adapter carries distinct xAI video frame/keyframe inputs
#[allow(clippy::too_many_arguments)]
pub async fn run_video(
    req: &ValidatedVideoRequest,
    first_frame: Option<&AdmittedMediaInput>,
    last_frame: Option<&AdmittedMediaInput>,
    keyframes: &[(f64, AdmittedMediaInput)],
    references: &[AdmittedMediaInput],
    source_video: Option<&AdmittedMediaInput>,
    api_key: &SecretPlaintext,
    endpoints: &ProviderEndpoints,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let client = api_http_client(XAI_POLL_REQ_TIMEOUT)?;
    let base = endpoints.xai_base.trim_end_matches('/');

    let (endpoint, body) = if let Some(vid) = source_video {
        (
            format!("{base}/v1/videos/edits"),
            json!({
                "model": req.profile.model_id,
                "prompt": req.prompt,
                "video": { "url": data_url(vid.mime_type, &vid.bytes) },
            }),
        )
    } else {
        let mut payload = json!({
            "model": req.profile.model_id,
            "prompt": req.prompt,
            "duration": req.duration_seconds,
        });
        if let Some(res) = &req.resolution {
            payload["resolution"] = json!(res);
        }
        // I2V inherits input image aspect ratio unless explicitly specified without first_frame.
        if first_frame.is_none()
            && let Some(ar) = &req.aspect_ratio
        {
            payload["aspect_ratio"] = json!(ar);
        }
        if let Some(audio) = req.audio {
            payload["generate_audio"] = json!(audio);
        }
        if let Some(first) = first_frame {
            payload["image"] = json!({ "url": data_url(first.mime_type, &first.bytes) });
        }
        if let Some(last) = last_frame {
            payload["last_frame"] = json!({ "url": data_url(last.mime_type, &last.bytes) });
        }
        if !references.is_empty() {
            let refs: Vec<Value> = references
                .iter()
                .map(|r| json!({ "url": data_url(r.mime_type, &r.bytes) }))
                .collect();
            payload["reference_images"] = Value::Array(refs);
        }
        if !keyframes.is_empty() {
            let kfs: Vec<Value> = keyframes
                .iter()
                .map(|(ts, img)| {
                    json!({
                        "image": { "url": data_url(img.mime_type, &img.bytes) },
                        "timestamp_s": ts,
                    })
                })
                .collect();
            payload["keyframes"] = Value::Array(kfs);
        }
        (format!("{base}/v1/videos/generations"), payload)
    };

    let submit = client
        .post(&endpoint)
        .header("Authorization", bearer_header(api_key))
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                "xAI video submit failed: {e}"
            )))
        })?;
    let status = submit.status();
    let text = read_body_limited(submit, METADATA_JSON_MAX_BYTES).await?;
    if !status.is_success() {
        return Err(classify_http_error("xAI", status, &text));
    }
    let submitted: Value = serde_json::from_str(&text)
        .map_err(|e| MediaGenError::Provider(format!("Invalid xAI video submit JSON: {e}")))?;
    let request_id = submitted
        .get("request_id")
        .and_then(Value::as_str)
        .ok_or_else(|| MediaGenError::Provider("xAI video submit missing request_id.".into()))?;

    let deadline = Instant::now() + endpoints.poll_timeout;
    let mut transient_poll_errors = 0u8;
    loop {
        if Instant::now() >= deadline {
            return Err(MediaGenError::Timeout(
                "xAI video generation timed out while polling.".into(),
            ));
        }
        let poll = client
            .get(format!("{base}/v1/videos/{request_id}"))
            .header("Authorization", bearer_header(api_key))
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "xAI video poll failed: {e}"
                )))
            })?;
        let p_status = poll.status();
        let p_text = read_body_limited(poll, METADATA_JSON_MAX_BYTES).await?;
        if !p_status.is_success() {
            if matches!(p_status.as_u16(), 502..=504) && transient_poll_errors < 3 {
                transient_poll_errors += 1;
                tokio::time::sleep(endpoints.poll_interval).await;
                continue;
            }
            return Err(classify_http_error("xAI", p_status, &p_text));
        }
        transient_poll_errors = 0;
        let current: Value = serde_json::from_str(&p_text)
            .map_err(|e| MediaGenError::Provider(format!("Invalid xAI video poll JSON: {e}")))?;
        let job_status = current
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending");
        match job_status {
            "done" | "completed" => {
                let video = current.get("video").ok_or_else(|| {
                    MediaGenError::Provider(
                        "xAI completed video response missing video field.".into(),
                    )
                })?;
                if video.get("respect_moderation").and_then(Value::as_bool) == Some(false) {
                    return Err(MediaGenError::SafetyBlocked(
                        "xAI declined the generated video under moderation policy.".into(),
                    ));
                }
                let url = video.get("url").and_then(Value::as_str).ok_or_else(|| {
                    MediaGenError::Provider("xAI completed video missing download url.".into())
                })?;
                reject_url_with_api_key(url)?;
                let bytes = download_media_url(
                    url,
                    HeaderMap::new(),
                    goat2_contracts::MEDIA_GENERATED_VIDEO_MAX_BYTES,
                    endpoints.download_policy,
                )
                .await?;
                let duration_ms = video
                    .get("duration")
                    .and_then(Value::as_f64)
                    .map(|s| (s * 1000.0).round() as u32)
                    .or(Some(req.duration_seconds * 1000));
                return Ok(ProviderMediaOutput {
                    bytes,
                    mime_hint: "video/mp4".to_owned(),
                    revised_prompt: None,
                    duration_ms,
                    has_audio: Some(req.audio.unwrap_or(true)),
                });
            }
            "failed" | "expired" | "cancelled" => {
                let msg = current
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("xAI video generation failed.");
                return Err(MediaGenError::Provider(
                    goat2_secret_redaction::redact_text(msg),
                ));
            }
            _ => {
                tokio::time::sleep(endpoints.poll_interval).await;
            }
        }
    }
}

fn reject_url_with_api_key(url: &str) -> Result<(), MediaGenError> {
    let lower = url.to_ascii_lowercase();
    if lower.contains("apikey=") || lower.contains("api_key=") {
        return Err(MediaGenError::SsrfBlocked(
            "Refused provider media URL containing embedded API key parameter.".into(),
        ));
    }
    Ok(())
}
