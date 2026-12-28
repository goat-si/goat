//! Native Rust Slack runtime: the Socket Mode bridge, Web API client, rate limiter and event
//! routing that `apps/engine-helper/src/slack/` ran in Node, served in-process behind the same
//! [crate::slack_transport::SlackTransport] seam and `slack/*` contract. The host uses it in-process.

pub mod agent_api;
pub mod agent_routing;
pub mod attachments;
pub mod download;
pub mod error;
pub mod format;
pub mod manifest;
pub mod messages;
mod ops;
mod ops_agent;
pub(crate) mod outbound_text;
pub mod params;
pub mod rate_limit;
pub mod redact;
pub mod routing;
pub mod sidecar;
pub mod socket;
pub mod streams;
pub mod token;
pub mod tools;
pub mod transport;
pub mod validate;
pub mod web_api;

#[cfg(test)]
mod tests;

pub(crate) use ops_agent::{AGENT_METHODS, dispatch_agent};
pub use transport::{NativeSlackOptions, NativeSlackTransport};
