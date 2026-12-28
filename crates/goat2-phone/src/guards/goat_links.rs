//! GOAT's own app links in `phone.openUrl` (owner decision, #7409).
//!
//! A custom scheme belongs to nobody: any app can register it. So the list is short and fixed, a link
//! has a strict shape, and it is sent only when no app but a GOAT app can take it.

use serde_json::{Value, json};

use super::ValidatedOpenUrl;
use crate::protocol::CommandReceipt;

/// Every scheme the GOAT apps register, with the bundle or package IDs that register it
/// (`apps/mobile-ios/Configs/*.xcconfig`, `apps/mobile-android/app/build.gradle.kts`; a test compares
/// them). An iOS build may also register its bundle ID as a scheme. No GOAT link uses that one, so it
/// is not listed.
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

/// Whether the part after `scheme:` is `//name...`, where the name is a plain word (GOAT links have
/// no port and no user), and everything is written in the characters a URL may have.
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

/// The receipt of a sent GOAT link without a word of the driver's own. A pairing link lets a phone in,
/// and drivers repeat the address, or a part of it, in answers and errors. Only codes stay.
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
