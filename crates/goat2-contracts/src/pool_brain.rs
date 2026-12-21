//! The Pool's brain for clients (W2-Pool, multi-desktop Bot home, Step 3): `host_status.poolBrain` says which
//! machine answers for the Pool's main bot now, which machine is the primary computer, and, while the primary
//! computer is asleep or offline, the failover notice; `pool_primary_set` names the primary computer or sets it
//! back to Auto. Machine ids are `MachineRef.nodeId`s, as the control record keeps them.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

pub(crate) fn read_optional_machine_id<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    crate::machine::read_id(d).map(Some)
}

// discipline-allow: suppression-reason serde's serialize_with passes the field by reference.
#[allow(clippy::ref_option)]
fn write_optional_machine_id<S: Serializer>(
    id: &Option<String>,
    ser: S,
) -> Result<S::Ok, S::Error> {
    match id {
        Some(id) => crate::machine::write_id(id, ser),
        None => ser.serialize_none(),
    }
}

fn valid(id: Option<&str>) -> Option<String> {
    id.filter(|id| crate::machine::valid_id(id))
        .map(str::to_owned)
}

/// The failover notice (goat2-host-core `bot::pool_brain::failover_notice`, as a status): the primary computer
/// is asleep or offline as far as the record shows, and `answeredBy` answers for the main bot meanwhile (none
/// when no machine that may answer is online). A client words it in its own language and keeps a dismissal under
/// `id`, which changes with every new brain lease, so a later failover shows again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolFailoverNotice {
    /// Stable for one failover: the asleep machine and the lease generation.
    #[schemars(length(min = 1, max = 300))]
    pub id: String,
    /// The primary computer that is asleep or offline.
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub sleeping_machine: String,
    /// The machine answering for the main bot meanwhile; omitted when none does.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_machine_id",
        serialize_with = "write_optional_machine_id"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub answered_by: Option<String>,
}

/// `host_status.poolBrain`: the Pool's brain as this machine's replica of the control record shows it. Sent only
/// while the Pool switch (`GOAT2_POOL`) is on and this machine is in a Pool with a running control record;
/// omitted otherwise, as a host before this field sends. In manual Pool mode (`host_status.poolOwner` absent)
/// the host answers `pool_primary_set`; in Automatic Hub mode (`host_status.poolOwner` present) Hub transfers
/// replace `pool_primary_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolBrainStatus {
    /// This machine.
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub machine: String,
    /// The primary computer the owner named with `pool_primary_set`; omitted for Auto.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_machine_id",
        serialize_with = "write_optional_machine_id"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub primary_set: Option<String>,
    /// The primary computer in effect: the one named, else (Auto) the Pool main bot's machine; omitted when
    /// neither is known yet.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_machine_id",
        serialize_with = "write_optional_machine_id"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub primary: Option<String>,
    /// The machine that holds the live brain lease and so answers for the main bot now; omitted when none does.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_machine_id",
        serialize_with = "write_optional_machine_id"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub answering: Option<String>,
    /// Set while the primary computer is asleep or offline.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PoolFailoverNotice")]
    pub failover: Option<PoolFailoverNotice>,
}

impl PoolBrainStatus {
    /// None when this machine's id could not be sent; other ids a `MachineRef` would refuse are left out, so
    /// the status frame still serializes.
    pub fn new(
        machine: &str,
        primary_set: Option<&str>,
        primary: Option<&str>,
        answering: Option<&str>,
        failover: Option<PoolFailoverNotice>,
    ) -> Option<Self> {
        let failover = failover.filter(|f| {
            crate::machine::valid_id(&f.sleeping_machine)
                && !f.id.is_empty()
                && f.id.len() <= 300
                && f.answered_by
                    .as_deref()
                    .is_none_or(crate::machine::valid_id)
        });
        crate::machine::valid_id(machine).then(|| Self {
            machine: machine.to_owned(),
            primary_set: valid(primary_set),
            primary: valid(primary),
            answering: valid(answering),
            failover,
        })
    }
}

/// Result of `pool_primary_set`: the primary computer the record now names; omitted for Auto.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolPrimaryResult {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_optional_machine_id",
        serialize_with = "write_optional_machine_id"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub primary_set: Option<String>,
}
