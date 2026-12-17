//! Where new work starts (#6216): the host setting [crate::HostSettings::default_execution_machine]
//! and a bot's [crate::BotProfile::default_work_machine_id].
//!
//! The setting is `"last"` (the machine the client last started new work on, kept by each client;
//! the default), `"hub"` (the fleet's Home machine) or a machine node id (the [crate::MachineRef]
//! node id rule). A client resolves it to a machine when a person opens a new thread, bot or
//! terminal; the host only stores it.

use serde::{Deserialize, Deserializer, Serializer};

/// The default: each client starts new work where it last did.
pub const DEFAULT_EXECUTION_MACHINE_LAST: &str = "last";
/// The fleet's Home machine.
pub const DEFAULT_EXECUTION_MACHINE_HUB: &str = "hub";

/// A machine node id as [crate::MachineRef] takes it: 1..=256 ASCII letters, digits, `.`, `_`
/// or `-`, starting with a letter or digit.
pub fn is_machine_node_id(s: &str) -> bool {
    crate::machine::valid_id(s)
}

/// `"last"`, `"hub"` or a machine node id.
pub fn is_default_execution_machine(s: &str) -> bool {
    s == DEFAULT_EXECUTION_MACHINE_LAST
        || s == DEFAULT_EXECUTION_MACHINE_HUB
        || is_machine_node_id(s)
}

pub fn default_execution_machine() -> String {
    DEFAULT_EXECUTION_MACHINE_LAST.to_owned()
}

/// [crate::HostSettings::default_execution_machine] on the wire: an invalid value is refused.
pub mod setting {
    use super::*;

    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        if is_default_execution_machine(v) {
            s.serialize_str(v)
        } else {
            s.serialize_str(DEFAULT_EXECUTION_MACHINE_LAST)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = String::deserialize(d)?;
        if is_default_execution_machine(&v) {
            Ok(v)
        } else {
            Err(serde::de::Error::custom(
                "defaultExecutionMachine must be \"last\", \"hub\" or a machine id",
            ))
        }
    }

    /// `update_settings`: absent leaves it, null is invalid, an invalid value is refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<String>, D::Error> {
        deserialize(d).map(Some)
    }

    /// The settings file: a value this build cannot use reads as `"last"`, so a hand-edited or
    /// damaged file never stops the host.
    pub fn deserialize_lenient<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = Option::<serde_json::Value>::deserialize(d)?;
        Ok(match v {
            Some(serde_json::Value::String(s)) if is_default_execution_machine(&s) => s,
            _ => default_execution_machine(),
        })
    }
}

/// [crate::BotProfile::default_work_machine_id]: a machine node id.
pub mod work_machine {
    use super::*;

    pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        match v.as_deref().filter(|id| is_machine_node_id(id)) {
            Some(id) => s.serialize_some(id),
            None => s.serialize_none(),
        }
    }

    /// A stored profile: an id this build cannot use reads as unset (the bot store never fails
    /// over it).
    pub fn deserialize_lenient<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<String>, D::Error> {
        let v = Option::<serde_json::Value>::deserialize(d)?;
        Ok(match v {
            Some(serde_json::Value::String(s)) if is_machine_node_id(&s) => Some(s),
            _ => None,
        })
    }

    /// `update_bot.defaultWorkMachineId`: absent leaves it, null clears it, a string sets it; an
    /// invalid id is refused.
    pub fn deserialize_patch<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<String>>, D::Error> {
        match Option::<String>::deserialize(d)? {
            None => Ok(Some(None)),
            Some(id) if is_machine_node_id(&id) => Ok(Some(Some(id))),
            Some(_) => Err(serde::de::Error::custom("invalid defaultWorkMachineId")),
        }
    }

    pub fn serialize_patch<S: Serializer>(
        v: &Option<Option<String>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match v {
            Some(Some(id)) => s.serialize_some(id),
            _ => s.serialize_none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        for ok in ["last", "hub", "mac-studio", "a1b2", "node.1_x-2"] {
            assert!(is_default_execution_machine(ok), "{ok}");
        }
        for bad in ["", "-x", "has space", "é", &"a".repeat(257)] {
            assert!(!is_default_execution_machine(bad), "{bad}");
        }
    }
}
