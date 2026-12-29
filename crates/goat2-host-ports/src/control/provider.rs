//! The provider instance id check (moved from goat2-host `control/provider.rs`, PART_HOT Wave 2 W2-ports):
//! the settings validators and the host's `provider.*` handlers use it.

use goat2_contracts::account_settings::MAX_ACCOUNT_NAME_CHARS;
use goat2_contracts::settings::provider_order;

use crate::api::ProviderUpdateArgs;

/// Validates a provider instance id: 1..=64 ASCII chars, starts with an ASCII letter,
/// followed by ASCII alphanumeric, `_`, or `-`.
pub fn validate_instance_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// What is wrong with the fields of a provider.update, before anything runs.
pub fn update_fields_error(args: &ProviderUpdateArgs) -> Option<String> {
    if args.enabled.is_none()
        && args.code_mode.is_none()
        && args.display_name.is_none()
        && args.paused.is_none()
        && args.account_order.is_none()
        && args.share_active_thread_mcp.is_none()
    {
        return Some(
            "at least one of enabled, codeMode, displayName, paused, accountOrder or shareActiveThreadMcp must be provided"
                .to_owned(),
        );
    }
    if let Some(name) = args.display_name.as_deref().map(str::trim)
        && (name.chars().count() > MAX_ACCOUNT_NAME_CHARS || name.chars().any(char::is_control))
    {
        return Some(format!(
            "displayName must be one line of at most {MAX_ACCOUNT_NAME_CHARS} characters"
        ));
    }
    if let Some(order) = &args.account_order
        && provider_order::clean(order.clone()).is_err()
    {
        return Some(
            "accountOrder must name each instance id once, and at most 128 of them".to_owned(),
        );
    }
    None
}
