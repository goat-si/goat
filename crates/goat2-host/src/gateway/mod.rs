//! External gateway primitives: read-only guest share links and authenticated inbound webhooks.

pub mod share_links;
pub mod store;
pub mod webhooks;

#[cfg(test)]
mod tests;
