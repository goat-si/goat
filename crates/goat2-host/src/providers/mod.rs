//! Providers (Part 2, docs/part2/provider-wire.md, owner-approved P2-M wire): the provider
//! instances the host knows, their probe results, and the `providers` list pushed to subscribers.
//!
//! Only drivers built into this host get entries: a row needs the driver's capabilities and probe,
//! which only its factory can give. Instances are kept in `<dataDir>/provider-instances.json`
//! (v1 settings `providerInstances`); every built-in driver has a default instance named after
//! its kind. Nothing is published until every enabled instance has been probed once, so a
//! subscriber never sees placeholder rows. A sign-in link an engine asked the person to open
//! (`EngineEvent::AuthRequired`, memory only) shows as `probe.auth.action` on its instance.

mod auth;
mod instances;
mod probe;
pub(crate) mod settings;
mod state;
mod target;
mod usage;
pub mod usage_ledger;

#[cfg(test)]
use state::{ACP_REGISTRY, DRIVER_CALL_DEADLINE};
pub(crate) use state::{MIN_SECRET_CHARS, PROBE_DEADLINE, secret_config_storage_key};
pub use state::{
    ProviderInstance, ProviderList, ProviderRefusal, Providers, REFRESH_ANSWER_WITHIN,
    RegistryAgents, UsageProducer, valid_instance_id,
};

#[cfg(test)]
mod tests_core;
#[cfg(test)]
mod tests_probe_secrets;
#[cfg(test)]
mod tests_settings;
#[cfg(test)]
mod tests_usage;
