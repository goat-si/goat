//! The owner's public webhook address (HostSettings.publicWebhookBaseUrl): the https base that senders on the internet
//! use to reach this host, for display in webhook addresses. The host never connects to it.
//!
//! The rules match parsePublicWebhookBaseUrl (packages/goat2-client/runtime/webhookAddress.ts); both test suites read
//! the same cases from public_webhook_base_url_v1.json.

use serde::{Deserialize, Deserializer, de};

/// Longest address the setting takes, in bytes.
pub const PUBLIC_WEBHOOK_BASE_URL_MAX_BYTES: usize = 2048;

/// Names the rule and never the value, which could hold a pasted credential.
pub const PUBLIC_WEBHOOK_BASE_URL_INVALID: &str = "public webhook address must be an https:// URL with a host and without user info, query, fragment, spaces or a trailing slash";

/// Whether raw is an https URL already in its canonical (WHATWG) spelling, without user info, query, fragment,
/// backslash, whitespace or trailing slash.
pub fn is_canonical(raw: &str) -> bool {
    if raw.len() > PUBLIC_WEBHOOK_BASE_URL_MAX_BYTES
        || !raw.starts_with("https://")
        || raw.ends_with('/')
        || raw
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '?' | '#' | '\\' | '\u{feff}'))
    {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none_or(str::is_empty)
    {
        return false;
    }
    // A bare origin has no slash to keep; any other address must be spelled as the parser writes it.
    if url.path() == "/" {
        url.origin().ascii_serialization() == raw
    } else {
        url.as_str() == raw
    }
}

/// The stored value for what a person entered: None clears the setting (an empty entry), an address must be canonical.
pub fn clean(raw: &str) -> Result<Option<String>, &'static str> {
    if raw.is_empty() {
        Ok(None)
    } else if is_canonical(raw) {
        Ok(Some(raw.to_owned()))
    } else {
        Err(PUBLIC_WEBHOOK_BASE_URL_INVALID)
    }
}

/// For update_settings: absent stays absent, null is refused, an empty string clears.
pub(crate) fn deserialize_present<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let raw = String::deserialize(d)?;
    clean(&raw).map_err(de::Error::custom)?;
    Ok(Some(raw))
}

/// For the settings file: a value this build refuses reads as unset, so the other settings still load.
pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| clean(raw).ok().flatten()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Cases {
        accepted: Vec<String>,
        refused: Vec<String>,
    }

    #[test]
    fn follows_the_cases_shared_with_the_client() {
        let cases: Cases =
            serde_json::from_str(include_str!("public_webhook_base_url_v1.json")).unwrap();
        assert!(!cases.accepted.is_empty() && !cases.refused.is_empty());
        for raw in &cases.accepted {
            assert_eq!(clean(raw), Ok(Some(raw.clone())), "{raw}");
        }
        for raw in &cases.refused {
            assert_eq!(clean(raw), Err(PUBLIC_WEBHOOK_BASE_URL_INVALID), "{raw:?}");
        }
        assert_eq!(clean(""), Ok(None));
    }

    #[test]
    fn the_length_is_bounded() {
        let base = "https://hooks.example.com/";
        let fits = format!(
            "{base}{}",
            "a".repeat(PUBLIC_WEBHOOK_BASE_URL_MAX_BYTES - base.len())
        );
        assert!(is_canonical(&fits));
        assert!(!is_canonical(&format!("{fits}a")));
    }

    #[test]
    fn the_frame_refuses_and_the_file_ignores_a_bad_address() {
        let frame = |url: serde_json::Value| {
            serde_json::from_value::<crate::ClientFrame>(serde_json::json!({
                "type": "update_settings", "reqId": "r", "clientRequestId": "c", "publicWebhookBaseUrl": url
            }))
        };
        assert!(frame("https://hooks.example.com".into()).is_ok());
        assert!(frame("".into()).is_ok());
        assert!(frame(serde_json::Value::Null).is_err());
        let refused = frame("https://user:hunter2@example.com".into()).unwrap_err();
        assert!(!refused.to_string().contains("hunter2"));

        #[derive(Deserialize)]
        struct File {
            #[serde(default, deserialize_with = "deserialize_file")]
            url: Option<String>,
        }
        let file = |json: &str| serde_json::from_str::<File>(json).unwrap().url;
        assert_eq!(
            file(r#"{"url":"https://a.example"}"#).as_deref(),
            Some("https://a.example")
        );
        for ignored in [
            r#"{}"#,
            r#"{"url":null}"#,
            r#"{"url":7}"#,
            r#"{"url":""}"#,
            r#"{"url":"http://a.example"}"#,
        ] {
            assert_eq!(file(ignored), None, "{ignored}");
        }
    }
}
