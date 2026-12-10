//! Official Google GenAI BYOK adapter (`/v1beta/interactions` for Nano Banana 3 & Omni 1.2 Flash)
//! plus Vertex AI Veo 3.1 (`:predictLongRunning` / `:fetchPredictOperation`).

use std::time::{Duration, Instant};

use base64::Engine as _;
use goat2_contracts::SecretPlaintext;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use crate::download::download_media_url;
use crate::error::MediaGenError;
use crate::inputs::AdmittedMediaInput;
use crate::providers::{
    IMAGE_JSON_MAX_BYTES, METADATA_JSON_MAX_BYTES, ProviderEndpoints, ProviderMediaOutput,
    VIDEO_JSON_MAX_BYTES, api_http_client, bearer_header, classify_http_error, read_body_limited,
};
use crate::validate::{ValidatedImageRequest, ValidatedVideoRequest};

const GOOGLE_IMAGE_TIMEOUT: Duration = Duration::from_secs(320);
const GOOGLE_POLL_REQ_TIMEOUT: Duration = Duration::from_secs(45);

pub async fn run_image(
    req: &ValidatedImageRequest,
    references: &[AdmittedMediaInput],
    mask: Option<&AdmittedMediaInput>,
    api_key: &SecretPlaintext,
    endpoints: &ProviderEndpoints,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let client = api_http_client(GOOGLE_IMAGE_TIMEOUT)?;
    let base = endpoints.google_base.trim_end_matches('/');

    let mut input_blocks: Vec<Value> = Vec::new();
    for (idx, img) in references.iter().enumerate() {
        let mut block = json!({
            "type": "image",
            "mime_type": img.mime_type,
            "data": base64::engine::general_purpose::STANDARD.encode(&img.bytes),
        });
        if idx == 0 && mask.is_some() {
            block["annotations"] = json!([{
                "type": "image_metadata",
                "reference_type": "base_image"
            }]);
        }
        input_blocks.push(block);
    }
    if let Some(mask_img) = mask {
        input_blocks.push(json!({
            "type": "image",
            "mime_type": mask_img.mime_type,
            "data": base64::engine::general_purpose::STANDARD.encode(&mask_img.bytes),
            "annotations": [{
                "type": "image_metadata",
                "reference_type": "mask"
            }]
        }));
    }
    input_blocks.push(json!({ "type": "text", "text": req.prompt }));

    let mut response_format = json!({ "type": "image" });
    if let Some(ar) = &req.aspect_ratio {
        response_format["aspect_ratio"] = json!(ar);
    }
    if let Some(res) = &req.resolution {
        response_format["image_size"] = json!(res);
    }
    if req.transparent_background {
        response_format["background"] = json!("transparent");
        response_format["mime_type"] = json!("image/png");
    }

    let mut body = json!({
        "model": req.profile.model_id,
        "input": input_blocks,
        "response_format": response_format,
    });
    if req.output_format == "svg" {
        body["generation_config"] = json!({
            "image_config": { "task": "svg_layering" }
        });
    }

    let resp = client
        .post(format!("{base}/v1beta/interactions"))
        .header("x-goog-api-key", api_key.as_str())
        .header("Api-Revision", "2026-05-20")
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                "Google image request failed: {e}"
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
        return Err(classify_http_error("Google GenAI", status, &text));
    }

    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| MediaGenError::Provider(format!("Invalid Google JSON response: {e}")))?;
    extract_interaction_media(
        &parsed,
        api_key,
        endpoints,
        goat2_contracts::MEDIA_GENERATED_IMAGE_MAX_BYTES,
        "image/png",
    )
    .await
}

// discipline-allow: suppression-reason internal adapter mirrors distinct vendor video inputs
#[allow(clippy::too_many_arguments)]
pub async fn run_video_omni(
    req: &ValidatedVideoRequest,
    first_frame: Option<&AdmittedMediaInput>,
    last_frame: Option<&AdmittedMediaInput>,
    references: &[AdmittedMediaInput],
    source_video: Option<&AdmittedMediaInput>,
    api_key: &SecretPlaintext,
    endpoints: &ProviderEndpoints,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let client = api_http_client(GOOGLE_POLL_REQ_TIMEOUT)?;
    let base = endpoints.google_base.trim_end_matches('/');

    let mut input_blocks: Vec<Value> = Vec::new();
    if let Some(first) = first_frame {
        input_blocks.push(json!({
            "type": "image",
            "role": "first_frame",
            "mime_type": first.mime_type,
            "data": base64::engine::general_purpose::STANDARD.encode(&first.bytes),
        }));
    }
    if let Some(last) = last_frame {
        input_blocks.push(json!({
            "type": "image",
            "role": "last_frame",
            "mime_type": last.mime_type,
            "data": base64::engine::general_purpose::STANDARD.encode(&last.bytes),
        }));
    }
    for img in references {
        input_blocks.push(json!({
            "type": "image",
            "role": "reference_image",
            "mime_type": img.mime_type,
            "data": base64::engine::general_purpose::STANDARD.encode(&img.bytes),
        }));
    }
    if let Some(vid) = source_video {
        input_blocks.push(json!({
            "type": "video",
            "mime_type": vid.mime_type,
            "data": base64::engine::general_purpose::STANDARD.encode(&vid.bytes),
        }));
    }
    input_blocks.push(json!({ "type": "text", "text": req.prompt }));

    let task = if source_video.is_some() {
        "edit"
    } else if !references.is_empty() {
        "reference_to_video"
    } else if first_frame.is_some() {
        "image_to_video"
    } else {
        "text_to_video"
    };

    let mut video_config = json!({
        "task": task,
        "duration": format!("{}s", req.duration_seconds),
    });
    if let Some(res) = &req.resolution {
        video_config["resolution"] = json!(res);
    }
    if let Some(ar) = &req.aspect_ratio {
        video_config["aspect_ratio"] = json!(ar);
    }
    if let Some(audio) = req.audio {
        video_config["generate_audio"] = json!(audio);
    }

    let body = json!({
        "model": req.profile.model_id,
        "background": true,
        "input": input_blocks,
        "video_config": video_config,
    });

    let resp = client
        .post(format!("{base}/v1beta/interactions"))
        .header("x-goog-api-key", api_key.as_str())
        .header("Api-Revision", "2026-05-20")
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                "Google video submit failed: {e}"
            )))
        })?;
    let status = resp.status();
    let text = read_body_limited(
        resp,
        if status.is_success() {
            VIDEO_JSON_MAX_BYTES
        } else {
            METADATA_JSON_MAX_BYTES
        },
    )
    .await?;
    if !status.is_success() {
        return Err(classify_http_error("Google GenAI", status, &text));
    }
    let mut current: Value = serde_json::from_str(&text)
        .map_err(|e| MediaGenError::Provider(format!("Invalid Google video JSON: {e}")))?;

    let deadline = Instant::now() + endpoints.poll_timeout;
    let mut transient_poll_errors = 0u8;
    loop {
        let state = current
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("completed");
        if matches!(state, "completed" | "done" | "succeeded") {
            let mut out = extract_interaction_media(
                &current,
                api_key,
                endpoints,
                goat2_contracts::MEDIA_GENERATED_VIDEO_MAX_BYTES,
                "video/mp4",
            )
            .await?;
            out.duration_ms = Some(req.duration_seconds * 1000);
            out.has_audio = Some(req.audio.unwrap_or(true));
            return Ok(out);
        }
        if matches!(state, "failed" | "cancelled" | "expired") {
            let msg = current
                .get("error")
                .and_then(|e| e.get("message").and_then(Value::as_str))
                .unwrap_or("Google video generation failed.");
            return Err(MediaGenError::Provider(
                goat2_secret_redaction::redact_text(msg),
            ));
        }
        if Instant::now() >= deadline {
            return Err(MediaGenError::Timeout(
                "Google video generation timed out while polling.".into(),
            ));
        }
        let id = current
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| MediaGenError::Provider("Google interaction missing id.".into()))?;
        tokio::time::sleep(endpoints.poll_interval).await;
        let poll_resp = client
            .get(format!("{base}/v1beta/interactions/{id}"))
            .header("x-goog-api-key", api_key.as_str())
            .header("Api-Revision", "2026-05-20")
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "Google video poll failed: {e}"
                )))
            })?;
        let p_status = poll_resp.status();
        let p_text = read_body_limited(
            poll_resp,
            if p_status.is_success() {
                VIDEO_JSON_MAX_BYTES
            } else {
                METADATA_JSON_MAX_BYTES
            },
        )
        .await?;
        if !p_status.is_success() {
            if matches!(p_status.as_u16(), 502..=504) && transient_poll_errors < 3 {
                transient_poll_errors += 1;
                continue;
            }
            return Err(classify_http_error("Google GenAI", p_status, &p_text));
        }
        transient_poll_errors = 0;
        current = serde_json::from_str(&p_text)
            .map_err(|e| MediaGenError::Provider(format!("Invalid Google poll JSON: {e}")))?;
    }
}

// discipline-allow: suppression-reason internal adapter mirrors distinct Vertex Veo request fields
#[allow(clippy::too_many_arguments)]
pub async fn run_video_vertex_veo(
    req: &ValidatedVideoRequest,
    first_frame: Option<&AdmittedMediaInput>,
    last_frame: Option<&AdmittedMediaInput>,
    access_token: &SecretPlaintext,
    project: &str,
    location: &str,
    endpoints: &ProviderEndpoints,
) -> Result<ProviderMediaOutput, MediaGenError> {
    if !validate_vertex_project(project) || !validate_vertex_location(location) {
        return Err(MediaGenError::InvalidRequest(
            "Invalid Vertex AI project or location.".into(),
        ));
    }
    let client = api_http_client(GOOGLE_POLL_REQ_TIMEOUT)?;
    let base = endpoints
        .vertex_base_template
        .replace("{location}", location);
    let base = base.trim_end_matches('/');
    let parsed = url::Url::parse(base)
        .map_err(|_| MediaGenError::InvalidRequest("Invalid Vertex AI endpoint.".into()))?;
    #[cfg(test)]
    let test_override = endpoints.allow_non_google_vertex_host;
    #[cfg(not(test))]
    let test_override = false;
    if !test_override
        && (parsed.scheme() != "https"
            || !parsed
                .host_str()
                .is_some_and(|host| host.ends_with(".googleapis.com"))
            || !parsed.username().is_empty()
            || parsed.password().is_some())
    {
        return Err(MediaGenError::InvalidRequest(
            "Invalid Vertex AI endpoint origin.".into(),
        ));
    }
    let model = req.profile.model_id;

    let mut instance = json!({ "prompt": req.prompt });
    if let Some(first) = first_frame {
        instance["image"] = json!({
            "bytesBase64Encoded": base64::engine::general_purpose::STANDARD.encode(&first.bytes),
            "mimeType": first.mime_type,
        });
    }
    if let Some(last) = last_frame {
        instance["lastFrame"] = json!({
            "bytesBase64Encoded": base64::engine::general_purpose::STANDARD.encode(&last.bytes),
            "mimeType": last.mime_type,
        });
    }
    let mut parameters = json!({
        "durationSeconds": req.duration_seconds,
        "sampleCount": 1,
    });
    if let Some(ar) = &req.aspect_ratio {
        parameters["aspectRatio"] = json!(ar);
    }
    if let Some(res) = &req.resolution {
        parameters["resolution"] = json!(res);
    }
    if let Some(audio) = req.audio {
        parameters["generateAudio"] = json!(audio);
    }

    let submit_url = format!(
        "{base}/v1/projects/{project}/locations/{location}/publishers/google/models/{model}:predictLongRunning"
    );
    let resp = client
        .post(&submit_url)
        .header("Authorization", bearer_header(access_token))
        .json(&json!({ "instances": [instance], "parameters": parameters }))
        .send()
        .await
        .map_err(|e| {
            MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                "Vertex AI Veo submit failed: {e}"
            )))
        })?;
    let status = resp.status();
    let text = read_body_limited(resp, METADATA_JSON_MAX_BYTES).await?;
    if !status.is_success() {
        return Err(classify_http_error("Vertex AI", status, &text));
    }
    let mut op: Value = serde_json::from_str(&text)
        .map_err(|e| MediaGenError::Provider(format!("Invalid Vertex AI JSON: {e}")))?;

    let deadline = Instant::now() + endpoints.poll_timeout;
    let fetch_url = format!(
        "{base}/v1/projects/{project}/locations/{location}/publishers/google/models/{model}:fetchPredictOperation"
    );
    while op.get("done").and_then(Value::as_bool) != Some(true) {
        if Instant::now() >= deadline {
            return Err(MediaGenError::Timeout(
                "Vertex AI Veo generation timed out while polling.".into(),
            ));
        }
        let op_name = op
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| MediaGenError::Provider("Vertex AI operation missing name.".into()))?;
        tokio::time::sleep(endpoints.poll_interval).await;
        let poll = client
            .post(&fetch_url)
            .header("Authorization", bearer_header(access_token))
            .json(&json!({ "operationName": op_name }))
            .send()
            .await
            .map_err(|e| {
                MediaGenError::Provider(goat2_secret_redaction::redact_text(&format!(
                    "Vertex AI Veo poll failed: {e}"
                )))
            })?;
        let p_status = poll.status();
        let p_text = read_body_limited(
            poll,
            if p_status.is_success() {
                VIDEO_JSON_MAX_BYTES
            } else {
                METADATA_JSON_MAX_BYTES
            },
        )
        .await?;
        if !p_status.is_success() {
            return Err(classify_http_error("Vertex AI", p_status, &p_text));
        }
        op = serde_json::from_str(&p_text)
            .map_err(|e| MediaGenError::Provider(format!("Invalid Vertex AI poll JSON: {e}")))?;
    }

    if let Some(err_msg) = op
        .get("error")
        .and_then(|e| e.get("message").and_then(Value::as_str))
    {
        return Err(MediaGenError::Provider(
            goat2_secret_redaction::redact_text(err_msg),
        ));
    }
    let sample = op
        .pointer("/response/videos/0")
        .or_else(|| op.pointer("/response/predictions/0"))
        .ok_or_else(|| {
            MediaGenError::Provider("Vertex AI Veo response had no video output.".into())
        })?;
    let bytes = if let Some(b64) = sample.get("bytesBase64Encoded").and_then(Value::as_str) {
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| {
                MediaGenError::Provider("Vertex AI returned invalid base64 video.".into())
            })?
    } else if let Some(uri) = sample.get("uri").and_then(Value::as_str) {
        download_media_url(
            uri,
            HeaderMap::new(),
            goat2_contracts::MEDIA_GENERATED_VIDEO_MAX_BYTES,
            endpoints.download_policy,
        )
        .await?
    } else {
        return Err(MediaGenError::Provider(
            "Vertex AI Veo output contained neither bytesBase64Encoded nor uri.".into(),
        ));
    };
    Ok(ProviderMediaOutput {
        bytes,
        mime_hint: "video/mp4".to_owned(),
        revised_prompt: None,
        duration_ms: Some(req.duration_seconds * 1000),
        has_audio: Some(req.audio.unwrap_or(true)),
    })
}

async fn extract_interaction_media(
    parsed: &Value,
    api_key: &SecretPlaintext,
    endpoints: &ProviderEndpoints,
    max_bytes: usize,
    default_mime: &str,
) -> Result<ProviderMediaOutput, MediaGenError> {
    let outputs = parsed
        .get("outputs")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            MediaGenError::Provider("Google interaction response missing outputs.".into())
        })?;

    // Choose the last generated media output block (matching Interactions API spec).
    let chosen = outputs
        .iter()
        .rev()
        .find(|item| {
            matches!(
                item.get("type").and_then(Value::as_str),
                Some("image" | "video")
            )
        })
        .ok_or_else(|| {
            MediaGenError::Provider("Google interaction returned no media output.".into())
        })?;

    let mime_hint = chosen
        .get("mime_type")
        .and_then(Value::as_str)
        .unwrap_or(default_mime)
        .to_owned();

    let bytes = if let Some(b64) = chosen.get("data").and_then(Value::as_str) {
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| MediaGenError::Provider("Google returned invalid base64 media.".into()))?
    } else if let Some(uri) = chosen.get("uri").and_then(Value::as_str) {
        let mut headers = HeaderMap::new();
        let same_origin = url::Url::parse(uri)
            .ok()
            .zip(url::Url::parse(&endpoints.google_base).ok())
            .is_some_and(|(u, base)| u.origin() == base.origin());
        if same_origin && let Ok(val) = HeaderValue::from_str(api_key.as_str()) {
            headers.insert(HeaderName::from_static("x-goog-api-key"), val);
        }
        download_media_url(uri, headers, max_bytes, endpoints.download_policy).await?
    } else {
        return Err(MediaGenError::Provider(
            "Google media output contained neither data nor uri.".into(),
        ));
    };

    Ok(ProviderMediaOutput {
        bytes,
        mime_hint,
        revised_prompt: None,
        duration_ms: None,
        has_audio: None,
    })
}

fn validate_vertex_location(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn validate_vertex_project(value: &str) -> bool {
    (6..=30).contains(&value.len())
        && value.as_bytes()[0].is_ascii_lowercase()
        && value.as_bytes()[value.len() - 1].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
