//! The context wire codec for the composers of a new task, a thread and a bot chat: saved records, draft links and the
//! references a message shows. `composer_prepare_message_for_send` is the send path of all three.

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::composer_subagent as core;

use crate::mobile_wire_ffi::FfiWireMachineRef;

use super::{FfiComposerCapabilityKind, FfiComposerContextError, FfiComposerContextRecordInput};

/// A stretch of text in UTF-16 units, as Swift and Kotlin strings count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiUtf16Range {
    pub start: u32,
    pub end: u32,
}

/// A link of a draft, outside code. `record` can go back into `composer_prepare_message_for_send` once the app has filled in
/// what a link does not carry, such as the machine of a thread.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerContextLink {
    pub label: String,
    pub capability: Option<FfiComposerCapabilityKind>,
    pub record: Option<FfiComposerContextRecordInput>,
    pub range: FfiUtf16Range,
}

fn contained<T>(run: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(run)).ok()
}

fn checked<T>(
    run: impl FnOnce() -> Result<T, core::ComposerContextError>,
) -> Result<T, FfiComposerContextError> {
    match contained(run) {
        Some(result) => result.map_err(Into::into),
        None => Err(FfiComposerContextError::InternalError),
    }
}

/// Reads a saved `contextRecords` array. Rows this version cannot read are left out. Text that is no array is an error.
#[uniffi::export]
pub fn composer_decode_context_records(
    json: String,
) -> Result<Vec<FfiComposerContextRecordInput>, FfiComposerContextError> {
    let records = checked(|| core::decode_context_records(&json))?;
    Ok(records.into_iter().map(Into::into).collect())
}

/// Writes a `contextRecords` array: cleaned, one record for each target, at most 32.
#[uniffi::export]
pub fn composer_encode_context_records(
    records: Vec<FfiComposerContextRecordInput>,
) -> Result<String, FfiComposerContextError> {
    checked(|| {
        let records: Vec<_> = records.into_iter().map(Into::into).collect();
        core::encode_context_records(&records)
    })
}

/// Checks a `contextRecords` array by the rules of the host and returns its length.
#[uniffi::export]
pub fn composer_validate_context_records(json: String) -> Result<u32, FfiComposerContextError> {
    checked(|| core::validate_context_records(&json))
}

#[uniffi::export]
pub fn composer_context_links(text: String) -> Vec<FfiComposerContextLink> {
    contained(|| {
        let links = core::context_draft_links(&text).into_iter();
        links
            .map(|link| FfiComposerContextLink {
                label: link.label,
                capability: link.capability.map(Into::into),
                record: link.record.map(Into::into),
                range: FfiUtf16Range {
                    start: link.range_start_utf16,
                    end: link.range_end_utf16,
                },
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The closed fences and code spans of a text, in order.
#[uniffi::export]
pub fn composer_closed_code_ranges(text: String) -> Vec<FfiUtf16Range> {
    contained(|| {
        let ranges = core::closed_code_ranges_utf16(&text).into_iter();
        ranges
            .map(|(start, end)| FfiUtf16Range { start, end })
            .collect()
    })
    .unwrap_or_default()
}

/// A message with its links as plain names, for the title of a new thread.
#[uniffi::export]
pub fn composer_context_plain_text(text: String) -> String {
    contained(|| core::context_plain_text(&text)).unwrap_or(text)
}

/// The reference a sent message shows for a record: an app, a window, a thread, a bot's chat or a tab with its address.
#[uniffi::export]
pub fn composer_format_context_reference(record: FfiComposerContextRecordInput) -> Option<String> {
    contained(|| core::format_context_reference(&record.into())).flatten()
}

/// The link a draft holds for a tab, or `None` for an id a mention cannot have.
#[uniffi::export]
pub fn composer_serialize_tab_link(title: String, mention_id: String) -> Option<String> {
    contained(|| core::serialize_composer_tab_link(&title, &mention_id)).flatten()
}

/// A mention id for a target, the same each time and different for each seed.
#[uniffi::export]
pub fn composer_context_mention_id(prefix: String, seed: String) -> String {
    contained(|| core::context_mention_id(&prefix, &seed)).unwrap_or(prefix)
}

/// The `app_<hex>` context id of an app, or `None` for one too long to fit.
#[uniffi::export]
pub fn composer_app_context_id(app_id: String) -> Option<String> {
    contained(|| core::app_context_id(&app_id)).flatten()
}

#[uniffi::export]
pub fn composer_app_id_of_context_id(context_id: String) -> Option<String> {
    contained(|| core::app_id_of_context_id(&context_id)).flatten()
}

/// Links a typed `@browser`, `@computer` or `@phone` and the names of picked apps, for a composer that writes them as plain
/// text. Call it before `composer_prepare_message_for_send`.
#[uniffi::export]
pub fn composer_link_plain_mentions(
    text: String,
    apps: Vec<FfiComposerContextRecordInput>,
) -> String {
    contained(|| {
        let apps: Vec<_> = apps.into_iter().map(Into::into).collect();
        core::link_plain_mentions(&text, &apps)
    })
    .unwrap_or(text)
}

/// The machine to name for a mentioned thread, with its name cleaned. `None` when the thread is on the target machine or the
/// id is not one a host takes. The app passes the thread's own machine, else the one it reaches the thread through.
#[uniffi::export]
pub fn composer_remote_machine_ref(
    node_id: String,
    name: Option<String>,
    target_environment_id: Option<String>,
) -> Option<FfiWireMachineRef> {
    let target = target_environment_id.as_deref();
    contained(|| core::remote_machine_ref(&node_id, name.as_deref(), target))
        .flatten()
        .map(|machine| FfiWireMachineRef {
            node_id: machine.node_id,
            name: machine.name,
        })
}
