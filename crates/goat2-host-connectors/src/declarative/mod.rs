//! Declarative connectors: a `connector.json` turned into MCP tools without running anyone's code.
//!
//! - [manifest]: the definition as data, [validate]: its rules;
//! - [template], [jsonpath], [arguments]: how arguments go into a request and values come out of an answer;
//! - [net]: address checks, the pinned client, size and time limits;
//! - [runtime]: the MCP answers, in two steps so an approval is only spent on a request that can be sent;
//! - [store]: the package on disk and its check against the registry record;
//! - [import]: the seven gates a `.zip` passes;
//! - [builtin]: GOAT's own definitions and templates.

pub mod arguments;
pub mod builtin;
pub mod import;
pub mod jsonpath;
pub mod manifest;
pub mod net;
pub mod runtime;
pub mod service;
pub mod store;
pub mod template;
pub mod validate;

#[cfg(test)]
mod tests;

pub use import::{ImportPreview, MAX_ARCHIVE_BYTES};
pub use runtime::{Access, Credentials, DeclarativeRuntime, Exchange, PreparedCalls};
pub use service::{DeclarativeError, TemplateConfig};
pub use store::{Connector, PackageSource};

/// The seven gates, in order. The first failure ends an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Archive,
    Entries,
    Manifest,
    Identity,
    Endpoint,
    Secrets,
    Commit,
}

/// Why a definition or package was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize)]
#[error("{message}")]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub gate: Gate,
    pub code: &'static str,
    pub message: String,
}

impl Refusal {
    pub fn new(gate: Gate, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            gate,
            code,
            message: message.into(),
        }
    }
}
