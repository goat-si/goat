//! Redaction of approval items and tool outputs before they reach the log.

use super::*;

pub(in crate::core) use goat2_host_ports::core::redaction::{
    json_values_occur, json_values_redacted,
};

pub(in crate::core) fn redact_approval_item(host: &Host, item: &mut goat2_contracts::TurnItem) {
    goat2_host_ports::core::redaction::redact_approval_item(
        host.inner.secrets.approval_values(),
        item,
    );
}

pub(in crate::core) fn redact_tool_output_values(host: &Host, body: &mut TurnItemBody) {
    goat2_host_ports::core::redaction::redact_tool_output_values(
        host.inner.secrets.approval_values(),
        body,
    );
}
