//! One check of one request, for webhooks whose endpoints and secrets are kept somewhere else, such as those of GOAT
//! apps. It is the check of [WebhookIngressGateway] in two steps and stores nothing: a request that claims no signature,
//! or an old one, is refused before anybody looks up the secret.

use std::collections::BTreeMap;
use std::time::Duration;

use super::request_parts::{HeaderLookup, lookup_header_ci, validate_timestamp_window};
use super::verifiers::{Attempt, Refusal};
use super::*;

/// How old a signed time may be.
const WINDOW_SECS: u32 = 300;

/// A request that says it is signed.
pub struct ClaimedOnce {
    request: InboundWebhookRequest,
    /// The header with the signature.
    header: String,
    /// The header with the signed time, when there is one.
    timestamp: Option<String>,
    now_ms: u64,
}

/// A request whose sender knows the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenOnce {
    /// Names what was signed: the same for the same request, another one for every other.
    pub key: String,
    /// How long the request could be sent again and pass.
    pub repeatable_for: Duration,
}

/// The only header that ends so.
fn only_header<'a>(headers: &'a BTreeMap<String, String>, end: &str) -> Option<&'a str> {
    let ends = |name: &&String| name.to_ascii_lowercase().ends_with(end);
    let mut found = headers.keys().filter(ends);
    let only = found.next().filter(|_| found.next().is_none());
    only.map(String::as_str)
}

impl ClaimedOnce {
    /// Reads what `headers` say about the signature of `body`: an HMAC-SHA256 in hex, with or without `sha256=` before it,
    /// in the only header that ends in `-signature-256`, else in the only one that ends in `-signature`. With a header of
    /// the same name that ends in `-timestamp` the signature covers `<timestamp>.<body>`, and the time may be five minutes
    /// old. Without one it covers the body, which then has to be a JSON object: so nobody can send a signed
    /// `<timestamp>.<body>` again as a body.
    pub fn read(
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
        now_ms: u64,
    ) -> Result<Self, WebhookIngressVerdict> {
        let named = ["-signature-256", "-signature"].iter().find_map(|end| {
            let name = only_header(&headers, end)?;
            let sender = &name[..name.len() - end.len()];
            Some((name.to_owned(), format!("{sender}-timestamp")))
        });
        let Some((header, timestamp)) = named.filter(|(name, _)| !headers[name].is_empty()) else {
            return Err(WebhookIngressVerdict::RejectedMissingSignature);
        };
        let timestamp = match lookup_header_ci(&headers, &timestamp) {
            HeaderLookup::Missing => {
                type Object = serde_json::Map<String, serde_json::Value>;
                if serde_json::from_slice::<Object>(&body).is_err() {
                    return Err(WebhookIngressVerdict::RejectedInvalidSignature);
                }
                None
            }
            HeaderLookup::Single(time)
                if validate_timestamp_window(time, now_ms, WINDOW_SECS).is_ok() =>
            {
                Some(timestamp)
            }
            _ => return Err(WebhookIngressVerdict::RejectedTimestampOutOfWindow),
        };
        Ok(Self {
            request: InboundWebhookRequest::new("once", headers, body),
            header,
            timestamp,
            now_ms,
        })
    }

    /// Checks the signature in constant time.
    pub fn verify(&self, secret: WebhookSecret) -> Result<ProvenOnce, WebhookIngressVerdict> {
        let sent = &self.request.headers[&self.header];
        let prefix = sent.starts_with("sha256=").then(|| "sha256=".to_owned());
        let (header, hex) = (self.header.clone(), WebhookSignatureEncoding::Hex);
        let mut endpoint = WebhookEndpoint::body_hmac("once", secret, header, prefix, hex);
        endpoint.config.replay_window_secs = WINDOW_SECS;
        if let Some(timestamp) = &self.timestamp {
            endpoint.config.timestamp_header = timestamp.clone();
            endpoint.scheme = WebhookAuthScheme::Standard;
            endpoint.timestamp_in_signed_payload = true;
        }
        let attempt = Attempt {
            req: &self.request,
            endpoint: &endpoint,
            now_ms: self.now_ms,
            arrived_at_ms: self.now_ms,
            evaluations: &AtomicU64::new(0),
        };
        let proof = attempt.authenticate().map_err(|refusal| match refusal {
            Refusal::Answered(verdict, _) => verdict,
            Refusal::Unknown => WebhookIngressVerdict::RejectedInvalidSignature,
        })?;
        let (seconds, _) = endpoint.replay_retention_secs();
        let key = proof.replay_keys.into_iter().next();
        Ok(ProvenOnce {
            key: key.ok_or(WebhookIngressVerdict::RejectedInvalidSignature)?,
            repeatable_for: Duration::from_secs(seconds),
        })
    }

    pub fn body(&self) -> &[u8] {
        &self.request.body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: u64 = 1_800_000_000_000;
    const BODY: &[u8] = br#"{"type":"message","id":"m1"}"#;

    fn key() -> WebhookSecret {
        WebhookSecret::new("whsec_of-one-bridge").unwrap()
    }

    fn check(headers: &[(&str, &str)], body: &[u8]) -> Result<ProvenOnce, WebhookIngressVerdict> {
        let own = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        let headers = headers.iter().map(own).collect();
        ClaimedOnce::read(headers, body.to_vec(), NOW_MS)?.verify(key())
    }

    fn sign(text: &[u8]) -> String {
        let mut mac = crate::hmac_key::hmac_sha256(key().as_bytes());
        mac.update(text);
        goat2_host_kit::primitives::hex_encode(&mac.finalize().into_bytes())
    }

    #[test]
    fn a_signed_request_passes_in_the_one_form_it_was_signed_in() {
        use WebhookIngressVerdict::*;
        let now = (NOW_MS / 1000).to_string();
        let timed = [now.as_bytes(), b".", BODY].concat();
        let (hex, timed_hex) = (sign(BODY), sign(&timed));
        let prefixed = format!("sha256={timed_hex}");
        let old = (NOW_MS / 1000 - 301).to_string();
        let old_hex = sign(&[old.as_bytes(), b".", BODY].concat());

        let with_time = [
            ("X-Bridge-Signature", prefixed.as_str()),
            ("X-Bridge-Timestamp", now.as_str()),
        ];
        let passed = check(&with_time, BODY).unwrap();
        assert_eq!(passed.repeatable_for.as_secs(), 361);
        assert_eq!(check(&with_time, BODY).unwrap(), passed);
        let github = [
            ("x-hub-signature-256", hex.as_str()),
            ("x-hub-signature", "sha1=0"),
        ];
        let body_only = check(&github, BODY).unwrap();
        assert_eq!(body_only.repeatable_for.as_secs(), 72 * 3600);
        assert_ne!(body_only.key, passed.key);

        for (headers, body, refused) in [
            (vec![], BODY, RejectedMissingSignature),
            (
                vec![("signature", hex.as_str())],
                BODY,
                RejectedMissingSignature,
            ),
            (
                vec![("a-signature", hex.as_str()), ("b-signature", hex.as_str())],
                BODY,
                RejectedMissingSignature,
            ),
            (vec![("a-signature", "")], BODY, RejectedMissingSignature),
            (vec![("a-signature", "zz")], BODY, RejectedInvalidSignature),
            (
                vec![("a-signature", hex.as_str())],
                b"{}",
                RejectedInvalidSignature,
            ),
            // The time was signed, and leaving it out or moving it into the body does not help.
            (vec![with_time[0]], BODY, RejectedInvalidSignature),
            (vec![with_time[0]], &timed, RejectedInvalidSignature),
            // The time was not signed.
            (
                vec![("X-Bridge-Signature", hex.as_str()), with_time[1]],
                BODY,
                RejectedInvalidSignature,
            ),
            (
                vec![
                    ("x-bridge-signature", old_hex.as_str()),
                    ("x-bridge-timestamp", old.as_str()),
                ],
                BODY,
                RejectedTimestampOutOfWindow,
            ),
        ] {
            assert_eq!(check(&headers, body), Err(refused), "{headers:?}");
        }
    }
}
