use std::sync::LazyLock;

use super::super::transport::{Ctx, GhError, Rest};
use crate::forge::ForgeError;
use regex::Regex;
use serde_json::{Value, json};

const LIMIT: usize = 4 * 1024 * 1024;

pub(super) fn allowed(location: &str, host: &str, origin: &str) -> bool {
    let Ok(u) = url::Url::parse(location) else {
        return false;
    };
    if !u.username().is_empty() || u.password().is_some() {
        return false;
    }
    // Replay fixtures substitute the isolated server origin for the storage host.
    if cfg!(test) && url::Url::parse(origin).is_ok_and(|o| u.origin() == o.origin()) {
        return true;
    }
    if u.scheme() != "https" {
        return false;
    }
    let name = u.host_str().unwrap_or_default();
    let storage = u.port().is_none()
        && (name.ends_with(".actions.githubusercontent.com")
            || name.ends_with(".blob.core.windows.net"));
    let instance = url::Url::parse(&format!("https://{host}")).is_ok_and(|instance| {
        !instance
            .host_str()
            .is_some_and(|name| name.eq_ignore_ascii_case("github.com"))
            && u.origin() == instance.origin()
    });
    storage || instance
}

static URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s<>\"']+"#).expect("valid ci_log url regex"));

fn redact(value: &str, host: &str, location: Option<&str>) -> String {
    let text = location.map_or_else(|| value.to_owned(), |loc| value.replace(loc, "[redacted]"));
    let urls_redacted = URL_RE.replace_all(&text, |caps: &regex::Captures<'_>| {
        let raw = &caps[0];
        match url::Url::parse(raw) {
            Err(_) => "[redacted]".to_owned(),
            Ok(u) => {
                let name = u.host_str().unwrap_or_default();
                let storage = name.ends_with(".actions.githubusercontent.com")
                    || name.ends_with(".blob.core.windows.net")
                    || (host != "github.com"
                        && name.eq_ignore_ascii_case(host.split(':').next().unwrap_or_default()));
                if u.query().is_some() && storage {
                    "[redacted]".to_owned()
                } else {
                    raw.to_owned()
                }
            }
        }
    });
    let query_redacted = goat2_host_kit::util::redact_url_query_credentials(&urls_redacted);
    goat2_secret_redaction::redact_text_with_replacement(&query_redacted, "[redacted]")
}
fn clean(v: &Value, max: usize, host: &str, location: Option<&str>) -> String {
    redact(v.as_str().unwrap_or_default(), host, location)
        .chars()
        .take(max)
        .collect()
}
async fn fallback_read(cx: &Ctx, path: String) -> Result<Value, ForgeError> {
    match cx.rest(Rest::get("readCheckJob", path)).await {
        Ok(r) if r.status == 200 => Ok(r.json().unwrap_or(Value::Null)),
        Err(GhError::RateLimited { retry_at, .. }) => Err(ForgeError::RateLimited { retry_at }),
        Err(e) if e.fence().is_some() => Err(e.fence().unwrap_or(ForgeError::Transport)),
        _ => Ok(Value::Null),
    }
}
async fn missing(
    cx: &Ctx,
    host: &str,
    prefix: &str,
    job: &str,
    detail: &str,
    location: Option<&str>,
) -> Result<Value, ForgeError> {
    let path = format!("{prefix}/check-runs/{job}");
    // The helper starts these reads together; replay requires recorded order.
    let check = fallback_read(cx, path.clone()).await?;
    let items = fallback_read(cx, format!("{path}/annotations?per_page=50")).await?;
    if !check["conclusion"].is_string() && check.get("output").is_none() && !items.is_array() {
        return Ok(json!({"log":null,"detail":detail}));
    }
    let conclusion = clean(&check["conclusion"], 128, host, location);
    let mut lines = vec![
        format!(
            "GitHub returned no log for this job{}.",
            if conclusion.is_empty() {
                String::new()
            } else {
                format!("; it concluded {conclusion}")
            }
        ),
        clean(&check["output"]["title"], 4096, host, location),
        clean(&check["output"]["summary"], 32768, host, location),
    ];
    if let Some(rows) = items.as_array() {
        for row in rows.iter().take(50) {
            let message = clean(&row["message"], 1024, host, location);
            if message.is_empty() {
                continue;
            }
            let file = clean(&row["path"], 1024, host, location);
            let level = clean(&row["annotation_level"], 128, host, location);
            let line = row["start_line"]
                .as_u64()
                .filter(|n| *n > 0 && *n <= u32::MAX.into())
                .map(|n| format!(":{n}"))
                .unwrap_or_default();
            lines.push(format!(
                "{}{}{}",
                if file.is_empty() {
                    String::new()
                } else {
                    format!("{file}{line} ")
                },
                if level.is_empty() {
                    String::new()
                } else {
                    format!("{level}: ")
                },
                message
            ));
        }
    }
    let text = lines
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(json!({"log":text.chars().take(256*1024).collect::<String>(),"detail":null}))
}
pub(super) async fn read(
    cx: &Ctx,
    host: &str,
    prefix: &str,
    job: &str,
    path: &str,
) -> Result<Value, ForgeError> {
    let (status, location) = cx
        .log_location(&format!("{path}/logs"))
        .await
        .map_err(|e| e.fence().unwrap_or(ForgeError::Transport))?;
    if status == 401 {
        return Err(ForgeError::Unauthenticated);
    }
    if status == 403 {
        return Err(ForgeError::Forbidden);
    }
    let Some(location) = location.filter(|_| status == 302) else {
        return missing(cx, host, prefix, job, "log unavailable or expired", None).await;
    };
    if !allowed(&location, host, &cx.urls.origin) {
        return Ok(json!({"log":null,"detail":"log storage refused"}));
    }
    match cx.storage_get(&location, LIMIT).await {
        Ok((status, body, false)) if (200..300).contains(&status) => {
            let body = String::from_utf8_lossy(&body);
            let body = body.strip_prefix('\u{feff}').unwrap_or(&body);
            if body.contains(&location) {
                return Ok(json!({"log":null,"detail":"log unavailable"}));
            }
            let body = redact(body, host, Some(&location));
            let mut lines: Vec<_> = body.split('\n').collect();
            if lines.last() == Some(&"") {
                lines.pop();
            }
            let tail = lines[lines.len().saturating_sub(200)..].join("\n");
            let tail: String = tail
                .chars()
                .rev()
                .take(256 * 1024)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            Ok(json!({"log":tail,"detail":null}))
        }
        Ok((_, _, true)) => {
            missing(
                cx,
                host,
                prefix,
                job,
                "log exceeds size limit",
                Some(&location),
            )
            .await
        }
        _ => {
            missing(
                cx,
                host,
                prefix,
                job,
                "log unavailable or expired",
                Some(&location),
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{allowed, redact};
    #[test]
    fn ghes_log_redirect_matches_instance_host_and_port() {
        assert!(allowed(
            "https://git.example:8443/log",
            "git.example:8443",
            "http://127.0.0.1:9"
        ));
        assert!(!allowed(
            "https://git.example:8444/log",
            "git.example:8443",
            "http://127.0.0.1:9"
        ));
        assert!(!allowed(
            "https://evil.example:8443/log",
            "git.example:8443",
            "http://127.0.0.1:9"
        ));
        assert!(!allowed(
            "https://foo.actions.githubusercontent.com:8443/log",
            "github.com",
            "https://api.github.com"
        ));
        assert!(!allowed(
            "https://foo.blob.core.windows.net:8443/log",
            "github.com",
            "https://api.github.com"
        ));
    }

    #[test]
    fn redact_scrubs_storage_urls_and_shared_secrets() {
        let loc = "https://pip.actions.githubusercontent.com/logs/1?sig=topsecret";
        let raw = format!(
            "loc {loc}\nblob https://x.blob.core.windows.net/c/1?sv=secret\n\
             safe https://github.com/org/repo/pull/1?w=1\n\
             gh ghp_0123456789abcdefghij key sk-abcdefghijklmnop \
             aws AKIAIOSFODNN7EXAMPLE url https://u:pass123@example.com/r \
             wsTicket=ticketSecret dpop=dpopSecret"
        );
        let cleaned = redact(&raw, "github.com", Some(loc));
        for secret in [
            "topsecret",
            "sv=secret",
            "ghp_0123456789abcdefghij",
            "sk-abcdefghijklmnop",
            "AKIAIOSFODNN7EXAMPLE",
            "pass123",
            "ticketSecret",
            "dpopSecret",
        ] {
            assert!(!cleaned.contains(secret), "{secret} leaked: {cleaned}");
        }
        assert!(cleaned.contains("https://github.com/org/repo/pull/1?w=1"));
    }
}
