//! `secret.fetch`: the typed arguments and the approval target. The router builds the target, and the
//! write gate reads it back, so both ends of its format live here.

use std::collections::BTreeMap;
use std::fmt;

use goat2_contracts::MAX_MANAGED_SECRET_NAME_UTF16;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const SECRET_FETCH_DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const SECRET_FETCH_DEFAULT_MAX_BYTES: u64 = 262_144;
const TIMEOUT_MS: std::ops::RangeInclusive<u64> = 1_000..=60_000;
const MAX_BYTES: std::ops::RangeInclusive<u64> = 1..=1_048_576;
const METHODS: [&str; 6] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];

/// `secret.fetch` arguments.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretFetchArgs {
    pub secret: String,
    pub url: String,
    #[serde(default)]
    pub method: Option<String>,
    /// Header name to template. A template holds `{{secret}}`, or `{{basic}}` with `username`.
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
}

/// Leaves out the URL, the header templates and the body: an agent can put private text in each.
impl fmt::Debug for SecretFetchArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretFetchArgs")
            .field("secret", &self.secret)
            .field("method", &self.method())
            .finish_non_exhaustive()
    }
}

impl SecretFetchArgs {
    pub fn method(&self) -> &str {
        self.method.as_deref().unwrap_or("GET")
    }

    pub fn method_allowed(&self) -> bool {
        METHODS.contains(&self.method())
    }

    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms.unwrap_or(SECRET_FETCH_DEFAULT_TIMEOUT_MS)
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes.unwrap_or(SECRET_FETCH_DEFAULT_MAX_BYTES)
    }

    /// The checks that need no host state. The request rules themselves live in
    /// `goat2_host_secrets::secret_fetch`.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.secret.trim().is_empty()
            || self.secret.encode_utf16().count() > MAX_MANAGED_SECRET_NAME_UTF16
            || self.secret.chars().any(char::is_control)
        {
            return Err("secret must be the name of a saved secret");
        }
        if !TIMEOUT_MS.contains(&self.timeout_ms()) {
            return Err("timeoutMs must be between 1000 and 60000");
        }
        if !MAX_BYTES.contains(&self.max_bytes()) {
            return Err("maxBytes must be between 1 and 1048576");
        }
        Ok(())
    }

    /// SHA-256 of every field that changes the request. Each field carries its length, and each
    /// optional field whether it is there, so two different requests never hash the same bytes.
    fn digest(&self) -> String {
        fn field(hash: &mut Sha256, text: &str) {
            hash.update((text.len() as u64).to_be_bytes());
            hash.update(text.as_bytes());
        }
        fn optional(hash: &mut Sha256, text: Option<&str>) {
            hash.update([u8::from(text.is_some())]);
            field(hash, text.unwrap_or_default());
        }
        let mut hash = Sha256::new();
        field(&mut hash, "secret.fetch:v1");
        field(&mut hash, &self.secret);
        optional(&mut hash, self.username.as_deref());
        field(&mut hash, self.method());
        field(&mut hash, &self.url);
        hash.update((self.headers.len() as u64).to_be_bytes());
        for (name, template) in &self.headers {
            field(&mut hash, name);
            field(&mut hash, template);
        }
        optional(&mut hash, self.body.as_deref());
        hash.update(self.timeout_ms().to_be_bytes());
        hash.update(self.max_bytes().to_be_bytes());
        hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// What the write gate knows about one call: the digest it binds, and the only parts of the request a
/// person sees on the approval card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretFetchGateTarget<'a> {
    pub digest: &'a str,
    pub method: &'a str,
    pub host: &'a str,
    pub secret: &'a str,
}

/// The gate target of one call, or `None` when the method or the URL cannot be shown to a person.
pub fn secret_fetch_gate_target(args: &SecretFetchArgs) -> Option<String> {
    if !args.method_allowed() {
        return None;
    }
    let url = url::Url::parse(&args.url).ok()?;
    let mut host = url.host_str()?.to_owned();
    if let Some(port) = url.port() {
        host.push_str(&format!(":{port}"));
    }
    let (digest, method) = (args.digest(), args.method());
    // The secret name comes last: it is the only part that is free text.
    Some(format!("{digest}\n{method}\n{host}\n{}", args.secret))
}

/// Reads a target built by [secret_fetch_gate_target].
pub fn parse_secret_fetch_gate_target(target: &str) -> Option<SecretFetchGateTarget<'_>> {
    let mut parts = target.splitn(4, '\n');
    let parsed = SecretFetchGateTarget {
        digest: parts.next()?,
        method: parts.next()?,
        host: parts.next()?,
        secret: parts.next()?,
    };
    let is_digest = |text: &str| text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    (is_digest(parsed.digest)
        && METHODS.contains(&parsed.method)
        && !parsed.host.is_empty()
        && !parsed.secret.is_empty())
    .then_some(parsed)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn base() -> Value {
        json!({
            "secret": "SHOP_KEY",
            "url": "https://api.example.com/v1/items?q=private-query",
            "method": "POST",
            "headers": {"Authorization": "Bearer {{secret}}", "X-Team": "blue"},
            "username": "login-ada",
            "body": "private-body",
            "timeoutMs": 5000,
            "maxBytes": 1000,
        })
    }

    fn args(value: Value) -> SecretFetchArgs {
        serde_json::from_value(value).unwrap()
    }

    fn target(value: Value) -> String {
        secret_fetch_gate_target(&args(value)).unwrap()
    }

    fn digest(value: Value) -> String {
        args(value).digest()
    }

    #[test]
    fn every_request_field_changes_the_digest() {
        let changes = [
            ("secret", json!("OTHER_KEY")),
            ("url", json!("https://api.example.com/v1/items?q=other")),
            ("method", json!("PUT")),
            (
                "headers",
                json!({"Authorization": "Token {{secret}}", "X-Team": "blue"}),
            ),
            (
                "headers",
                json!({"Authorization": "Bearer {{secret}}", "X-Crew": "blue"}),
            ),
            ("headers", json!({"Authorization": "Bearer {{secret}}"})),
            // The same characters, split differently between a name and its template.
            (
                "headers",
                json!({"Authorization": "Bearer {{secret}}", "X-Teamb": "lue"}),
            ),
            ("username", json!("login-grace")),
            ("username", json!("")),
            ("username", Value::Null),
            ("body", json!("other-body")),
            ("body", json!("")),
            ("body", Value::Null),
            ("timeoutMs", json!(5001)),
            ("maxBytes", json!(1001)),
        ];
        let expected = changes.len() + 1;
        let mut digests = std::collections::BTreeSet::from([digest(base())]);
        for (field, value) in changes {
            let mut changed = base();
            changed[field] = value;
            digests.insert(digest(changed));
        }
        assert_eq!(digests.len(), expected);
        assert_eq!(target(base()), target(base()), "a repeat keeps its target");
    }

    #[test]
    fn a_default_and_its_written_value_are_the_same_request() {
        let short = json!({"secret": "K", "url": "https://a.example/", "headers": {}});
        let mut full = short.clone();
        full["method"] = json!("GET");
        full["timeoutMs"] = json!(30_000);
        full["maxBytes"] = json!(262_144);
        assert_eq!(target(short), target(full));
    }

    #[test]
    fn the_target_shows_only_the_method_the_host_and_the_secret_name() {
        let text = target(base());
        let parsed = parse_secret_fetch_gate_target(&text).unwrap();
        assert_eq!(
            (parsed.method, parsed.host, parsed.secret),
            ("POST", "api.example.com", "SHOP_KEY")
        );
        for hidden in [
            "private-query",
            "private-body",
            "Bearer",
            "/v1/items",
            "login-ada",
        ] {
            assert!(!text.contains(hidden), "{hidden} in {text}");
        }
        // The host is the one the request goes to, whatever stands before the @.
        let mut lookalike = base();
        lookalike["url"] = json!("https://api.example.com@evil.example:8443/");
        let text = target(lookalike);
        assert_eq!(
            parse_secret_fetch_gate_target(&text).unwrap().host,
            "evil.example:8443"
        );
    }

    #[test]
    fn a_method_or_url_that_cannot_be_shown_has_no_target() {
        for (field, value) in [("method", "TRACE"), ("method", "get"), ("url", "not a url")] {
            let mut call = base();
            call[field] = json!(value);
            assert_eq!(secret_fetch_gate_target(&args(call)), None, "{value}");
        }
        for bad in ["", "digest", "abc\nGET\nhost\nname"] {
            assert_eq!(parse_secret_fetch_gate_target(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn unknown_fields_and_values_out_of_range_are_refused() {
        for field in ["host", "clientRequestId", "followRedirects"] {
            let mut call = base();
            call[field] = json!("x");
            assert!(
                serde_json::from_value::<SecretFetchArgs>(call).is_err(),
                "{field}"
            );
        }
        for (field, value, ok) in [
            ("timeoutMs", json!(999), false),
            ("timeoutMs", json!(1_000), true),
            ("timeoutMs", json!(60_000), true),
            ("timeoutMs", json!(60_001), false),
            ("maxBytes", json!(0), false),
            ("maxBytes", json!(1), true),
            ("maxBytes", json!(1_048_576), true),
            ("maxBytes", json!(1_048_577), false),
            ("secret", json!("  "), false),
            ("secret", json!("A\nB"), false),
            ("secret", json!("k".repeat(128)), true),
            ("secret", json!("k".repeat(129)), false),
        ] {
            let mut call = base();
            call[field] = value.clone();
            assert_eq!(args(call).check().is_ok(), ok, "{field} {value}");
        }
    }

    #[test]
    fn debug_output_holds_no_request_text() {
        let text = format!("{:?}", args(base()));
        for hidden in ["private-query", "private-body", "Bearer"] {
            assert!(!text.contains(hidden), "{text}");
        }
    }
}
