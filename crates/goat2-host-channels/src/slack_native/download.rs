//! SSRF-hardened Slack file download (`apps/engine-helper/src/slack/fileDownload.ts`): Slack file
//! hosts only, redirects followed by hand and re-checked hop by hop (at most 3), the bot token
//! sent only to the first URL's origin, every hop a rate-limited, lease-fenced attempt, and a byte
//! cap enforced on the declared length and while reading.

use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, LOCATION, RETRY_AFTER};

use super::attachments::{DEFAULT_MAX_ATTACHMENT_BYTES, is_allowed_slack_download_url};
use super::error::SlackError;
use super::web_api::{ApiCtx, FILE_TIMEOUT, net_error};

const MAX_DOWNLOAD_REDIRECTS: usize = 3;
/// Rate-limit lane for file hops (tier 4).
pub const SLACK_FILE_DOWNLOAD_TASK: &str = "files.download";

/// `SlackDownloadedFile`.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadedFile {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

/// `scheme://host[:port]` of a URL, never its path or query (`describeUrlForError`).
fn describe(raw: &str) -> String {
    match url::Url::parse(raw) {
        Ok(url) => {
            let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!(
                "{}://{}{port}",
                url.scheme(),
                url.host_str().unwrap_or_default()
            )
        }
        Err(_) => "an unparsable URL".to_owned(),
    }
}

/// `callSlackDownloadFile`.
pub async fn download_file(
    ctx: &ApiCtx,
    raw_url: &str,
    max_bytes: Option<u64>,
) -> Result<DownloadedFile, SlackError> {
    let max = max_bytes
        .filter(|m| *m > 0)
        .map_or(DEFAULT_MAX_ATTACHMENT_BYTES, |m| {
            m.min(DEFAULT_MAX_ATTACHMENT_BYTES)
        });
    if !is_allowed_slack_download_url(raw_url) {
        return Err(SlackError::download(
            "disallowed_url",
            &format!("refusing to download from {}", describe(raw_url)),
        ));
    }
    let mut current = url::Url::parse(raw_url).map_err(|_| {
        SlackError::download(
            "disallowed_url",
            "refusing to download from an unparsable URL",
        )
    })?;
    let token_origin = current.origin();
    for _hop in 0..=MAX_DOWNLOAD_REDIRECTS {
        let send_token = current.origin() == token_origin;
        let hop_url = ctx.http.route(current.as_str(), false);
        let response = ctx
            .schedule(SLACK_FILE_DOWNLOAD_TASK, None, || {
                let mut request = ctx.http.files_client().get(&hop_url).timeout(FILE_TIMEOUT);
                if send_token && let Some(bearer) = ctx.token.bearer() {
                    request = request.header(AUTHORIZATION, bearer);
                }
                async move {
                    let answer = request.send().await.map_err(|err| {
                        ctx.network_failure(SlackError::download("network_error", &net_error(err)))
                    })?;
                    if answer.status().as_u16() == 429 {
                        let header = answer
                            .headers()
                            .get(RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        return Err(SlackError::rate_limited(
                            "file download rate limited (HTTP 429)",
                            header,
                        ));
                    }
                    Ok(answer)
                }
            })
            .await?;
        let status = response.status();
        if status.is_redirection() {
            let target = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|location| current.join(location).ok());
            match target {
                Some(next) if is_allowed_slack_download_url(next.as_str()) => {
                    current = next;
                    continue;
                }
                other => {
                    let to =
                        other.map_or_else(|| "no location".to_owned(), |t| describe(t.as_str()));
                    return Err(SlackError::download(
                        "disallowed_redirect",
                        &format!("refusing a file redirect to {to}"),
                    ));
                }
            }
        }
        if !status.is_success() {
            return Err(SlackError::download(
                "http_error",
                &format!("file download failed with HTTP {}", status.as_u16()),
            ));
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if content_type == "text/html" {
            return Err(SlackError::download(
                "login_page",
                "Slack answered with an HTML page instead of the file (missing files:read?)",
            ));
        }
        let declared = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<u64>().ok());
        if declared.is_some_and(|len| len > max) {
            return Err(too_big(max));
        }
        let bytes = read_capped(response, max).await?;
        return Ok(DownloadedFile {
            bytes,
            content_type,
        });
    }
    Err(SlackError::download(
        "too_many_redirects",
        &format!("file download redirected more than {MAX_DOWNLOAD_REDIRECTS} times"),
    ))
}

fn too_big(max: u64) -> SlackError {
    SlackError::download("size_exceeded", &format!("file is larger than {max} bytes"))
}

async fn read_capped(mut response: reqwest::Response, max: u64) -> Result<Vec<u8>, SlackError> {
    let mut out = Vec::new();
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|err| SlackError::download("network_error", &net_error(err)))?;
        let Some(chunk) = chunk else {
            return Ok(out);
        };
        if (out.len() + chunk.len()) as u64 > max {
            return Err(too_big(max));
        }
        out.extend_from_slice(&chunk);
    }
}
