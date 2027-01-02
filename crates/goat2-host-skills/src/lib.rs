//! Host skill inventory, built-ins and plugins, re-exported as `goat2_host::skills`.

pub mod commands;
mod skills;

pub use skills::*;

/// Parses a TOML configuration document into a JSON value without leaking file contents in errors.
pub fn parse_toml_to_json(raw: &str) -> Result<serde_json::Value, String> {
    toml::from_str(raw).map_err(|_| "it is not valid TOML".to_owned())
}
