//! Any app can register a scheme. Require a listed GOAT link shape and exclusively GOAT handlers
//! for `phone.openUrl` (#7409).

use serde_json::{Value, json};

use super::ValidatedOpenUrl;
use crate::protocol::CommandReceipt;

/// Match `apps/mobile-ios/Configs/*.xcconfig` and `apps/mobile-android/app/build.gradle.kts`. Omit
/// iOS bundle-ID schemes unused by GOAT links.
pub const GOAT_APP_LINKS: &[(&str, &[&str])] = &[
    ("goat2", &["si.goat.goat2.mobile", "si.goat.goat2.native"]),
    (
        "goat2-dev",
        &["si.goat.goat2.mobile.dev", "si.goat.goat2.native.dev"],
    ),
    ("goat2-native", &["si.goat.goat2.native"]),
    ("goat2-native-dev", &["si.goat.goat2.native.dev"]),
    ("goat2-preview", &["si.goat.goat2.native"]),
];

/// The apps that take links of `scheme` (lower case), or `None` when it is no GOAT scheme.
pub(crate) fn goat_link_apps(scheme: &str) -> Option<&'static [&'static str]> {
    GOAT_APP_LINKS
        .iter()
        .find(|(known, _)| *known == scheme)
        .map(|(_, apps)| *apps)
}

/// Whether `app` is one of `apps`. App IDs are compared exactly, as the systems do.
pub(crate) fn takes_goat_link(apps: &[&str], app: &str) -> bool {
    apps.contains(&app.trim())
}

/// Require `//name` with a plain name, no port or user, and only URL characters.
pub(crate) fn is_goat_link_rest(rest: &str) -> bool {
    let Some(link) = rest.strip_prefix("//") else {
        return false;
    };
    let end = link.find(['/', '?', '#']).unwrap_or(link.len());
    let name = &link[..end];
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && has_only_url_characters(link)
}

fn has_only_url_characters(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.iter().enumerate().all(|(at, byte)| match byte {
        b'%' => bytes
            .get(at + 1..at + 3)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)),
        _ => byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=".contains(byte),
    })
}

/// Retain codes only. Driver messages may echo all or part of a pairing link.
pub(crate) fn goat_link_receipt(
    method: &str,
    link: &ValidatedOpenUrl,
    receipt: CommandReceipt,
) -> CommandReceipt {
    let code_only = |code: &str| {
        let plain = (1..=48).contains(&code.len())
            && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        (plain && !link.normalized.contains(code)).then(|| code.to_owned())
    };
    let mut detail = json!({ "method": method, "scheme": link.scheme });
    let given = receipt.detail.get("code").and_then(Value::as_str);
    if let Some(code) = given.and_then(code_only) {
        detail["code"] = code.into();
    }
    let error_code = receipt
        .error_code
        .map(|code| code_only(&code).unwrap_or_else(|| "phone_refused".to_owned()));
    CommandReceipt {
        detail,
        error_code,
        // Free text of the driver too, and nothing uses it after an open.
        snapshot_id: None,
        ..receipt
    }
}

#[cfg(test)]
#[path = "goat_links_tests.rs"]
mod tests;
