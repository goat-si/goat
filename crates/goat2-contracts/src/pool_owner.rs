//! Applied auto Hub identity and Bot Home roster on the host status feed.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

/// Only a ready owner can receive a send, subject to the destination's own authority check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PoolOwnerPhase {
    Preparing,
    Ready,
    Unavailable,
}

/// One applied view. A change to either decimal counter invalidates earlier client reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolOwner {
    #[serde(with = "version")]
    #[ts(type = "1")]
    #[schemars(with = "u8", extend("const" = 1))]
    pub v: u8,
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub cluster_id: String,
    #[serde(with = "counter")]
    #[ts(type = "string")]
    #[schemars(with = "String", regex(pattern = r"^[1-9][0-9]{0,19}$"))]
    pub generation: u64,
    #[serde(with = "counter")]
    #[ts(type = "string")]
    #[schemars(with = "String", regex(pattern = r"^[1-9][0-9]{0,19}$"))]
    pub roster_revision: u64,
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
    pub phase: PoolOwnerPhase,
    /// Stable originDevice/botId keys mapped to physical bot IDs on this Hub.
    #[serde(with = "roster")]
    #[ts(type = "Record<string, string>")]
    #[schemars(with = "BTreeMap<String, String>", extend("minProperties" = 1, "maxProperties" = 256))]
    pub roster: BTreeMap<String, String>,
}

mod version {
    use super::*;
    pub fn serialize<S: Serializer>(v: &u8, s: S) -> Result<S::Ok, S::Error> {
        if *v != 1 {
            return Err(ser::Error::custom("unsupported Pool owner version"));
        }
        s.serialize_u8(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
        match u8::deserialize(d)? {
            1 => Ok(1),
            _ => Err(de::Error::custom("unsupported Pool owner version")),
        }
    }
}

pub(crate) mod counter {
    use super::*;
    pub fn serialize<S: Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
        if *v == 0 {
            return Err(ser::Error::custom("zero Pool owner counter"));
        }
        s.collect_str(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let text = String::deserialize(d)?;
        text.parse::<u64>()
            .ok()
            .filter(|n| *n != 0 && n.to_string() == text)
            .ok_or_else(|| de::Error::custom("invalid Pool owner counter"))
    }
}

mod roster {
    use super::*;

    fn check(rows: &BTreeMap<String, String>) -> Result<(), &'static str> {
        let mut ids = BTreeSet::new();
        let valid_bot = |id: &str| {
            !matches!(id, "" | "." | "..")
                && id.trim() == id
                && id.len() <= 4096
                && !id.contains(['/', '\\'])
                && !id.chars().any(char::is_control)
        };
        if !(1..=256).contains(&rows.len())
            || !rows.iter().all(|(key, id)| {
                key.len() <= 4096
                    && key.split_once('/').is_some_and(|(device, bot)| {
                        crate::machine::valid_id(device) && valid_bot(bot)
                    })
                    && valid_bot(id)
                    && ids.insert(id)
            })
        {
            return Err("invalid Pool owner roster");
        }
        Ok(())
    }

    pub fn serialize<S: Serializer>(
        rows: &BTreeMap<String, String>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        check(rows).map_err(ser::Error::custom)?;
        rows.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, String>, D::Error> {
        let rows = BTreeMap::deserialize(d)?;
        check(&rows).map_err(de::Error::custom)?;
        Ok(rows)
    }
}
