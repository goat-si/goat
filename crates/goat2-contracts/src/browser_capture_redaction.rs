//! Where browser captures (screenshots, recordings, printed PDFs) hide passwords, secrets and other sensitive content.
//!
//! A person's setting ([crate::HostSettings::browser_capture_redaction]). It never lifts what guards a secret GOAT
//! filled itself, nor the blocked browser hosts. Electron applies the same rule (packages/browser-core
//! src/shared/browserPolicy.ts).

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// Which pages a browser capture is screened on.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserCaptureRedaction {
    /// Every site, local ones included.
    All,
    /// Every site except the ones this computer serves to itself ([is_loopback_origin]).
    #[default]
    SkipLocalhost,
    /// No site.
    Off,
}

/// For the settings file: a value this build does not know (a newer build wrote it) screens every site.
pub fn deserialize_lenient<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BrowserCaptureRedaction, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or(BrowserCaptureRedaction::All))
}

/// Whether an origin or URL is an http(s) page on this computer: exactly localhost, 127.0.0.1 or [::1], or a name under
/// .localhost. The parsed host decides, so localhost.example.com and user info are never taken for one.
pub fn is_loopback_origin(origin: &str) -> bool {
    let Ok(url) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    url.host_str().is_some_and(|host| {
        matches!(host, "localhost" | "127.0.0.1" | "[::1]")
            || host
                .strip_suffix(".localhost")
                .is_some_and(|name| !name.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_parsed_loopback_host_counts_as_local() {
        for local in [
            "http://localhost",
            "http://localhost:3000/login?next=/a",
            "https://LOCALHOST:8443/",
            "http://127.0.0.1:5173/",
            "http://[::1]:8080/",
            "http://app.localhost:3000/",
            "http://a.b.localhost/",
        ] {
            assert!(is_loopback_origin(local), "{local}");
        }
        for other in [
            "https://localhost.evil.com/",
            "https://127.0.0.1.evil.com/",
            "https://example.com/",
            "https://example.com/?u=http://localhost",
            "https://localhost@evil.com/",
            "https://notlocalhost/",
            "https://evil-localhost/",
            "https://.localhost.evil.com/",
            "http://127.0.0.2/",
            "http://192.168.0.10/",
            "http://0.0.0.0/",
            "file:///localhost/index.html",
            "data:text/html,localhost",
            "about:blank",
            "null",
            "localhost",
            "",
        ] {
            assert!(!is_loopback_origin(other), "{other}");
        }
    }
}
