//! Keys in composer text for Swift and Kotlin ([goat2_client_core::composer_subagent::secret_scan] and `secret_refs`).
//! Synchronous. If a scan fails, the whole text counts as a key, so nothing is stored or sent by mistake.

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::composer_subagent::{self as core, SecretReferenceKind};

/// A key in a text, by its UTF-8 bytes and its UTF-16 units. It carries no value.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerSecret {
    pub rule_id: String,
    pub suggested_name: String,
    pub utf8_start: u32,
    pub utf8_end: u32,
    pub utf16_start: u32,
    pub utf16_end: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSecretReferenceKind {
    Token,
    Vault,
    Chip,
    File,
}

/// How a message names a key without its value.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSecretReference {
    pub kind: FfiSecretReferenceKind,
    pub name: String,
    pub utf8_start: u32,
    pub utf8_end: u32,
    pub utf16_start: u32,
    pub utf16_end: u32,
}

/// `unfinished` also finds a key that is still being typed, for text that is about to be stored.
#[uniffi::export]
pub fn scan_composer_secrets(text: String, unfinished: bool) -> Vec<FfiComposerSecret> {
    let scan = || {
        core::scan_composer_secrets(&text, unfinished)
            .into_iter()
            .map(|hit| FfiComposerSecret {
                rule_id: hit.rule_id.to_owned(),
                suggested_name: hit.suggested_name,
                utf8_start: hit.utf8.start as u32,
                utf8_end: hit.utf8.end as u32,
                utf16_start: hit.utf16.start as u32,
                utf16_end: hit.utf16.end as u32,
            })
            .collect()
    };
    catch_unwind(AssertUnwindSafe(scan)).unwrap_or_else(|_| {
        vec![FfiComposerSecret {
            rule_id: "scan-failed".to_owned(),
            suggested_name: "SECRET_TOKEN".to_owned(),
            utf8_start: 0,
            utf8_end: text.len() as u32,
            utf16_start: 0,
            utf16_end: text.encode_utf16().count() as u32,
        }]
    })
}

/// Whether `name` may stand for a key in a message. It must hold neither a key nor `value`.
#[uniffi::export]
pub fn is_valid_composer_secret_name(name: String, value: Option<String>) -> bool {
    let value = value.map(zeroize::Zeroizing::new);
    catch_unwind(|| core::is_valid_secret_name(&name, value.as_deref().map(String::as_str)))
        .unwrap_or(false)
}

/// The keys a message names, in order and outside of code.
#[uniffi::export]
pub fn read_secret_references(text: String) -> Vec<FfiSecretReference> {
    let read = || {
        core::read_secret_references(&text)
            .into_iter()
            .map(|one| FfiSecretReference {
                kind: match one.kind {
                    SecretReferenceKind::Token => FfiSecretReferenceKind::Token,
                    SecretReferenceKind::Vault => FfiSecretReferenceKind::Vault,
                    SecretReferenceKind::Chip => FfiSecretReferenceKind::Chip,
                    SecretReferenceKind::File => FfiSecretReferenceKind::File,
                },
                name: one.name,
                utf8_start: one.utf8.start as u32,
                utf8_end: one.utf8.end as u32,
                utf16_start: one.utf16.start as u32,
                utf16_end: one.utf16.end as u32,
            })
            .collect()
    };
    catch_unwind(read).unwrap_or_default()
}

/// Whether `text` is a whole `op://vault/item/field` reference.
#[uniffi::export]
pub fn is_one_password_reference(text: String) -> bool {
    catch_unwind(|| core::is_one_password_reference(&text)).unwrap_or(false)
}
