//! Serde adapters for reusing `ThreadOrder`, `GroupCounts`, and `FillGroupId` without modifying
//! their owning files.

use super::list_fill::FillGroupId;
use super::summary::GroupCounts;
use super::thread_order::ThreadOrder;

pub(crate) mod thread_order_serde {
    use super::ThreadOrder;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(val: &ThreadOrder, s: S) -> Result<S::Ok, S::Error> {
        match val {
            ThreadOrder::LastActivity => s.serialize_str("last_activity"),
            ThreadOrder::Created => s.serialize_str("created"),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ThreadOrder, D::Error> {
        let raw = String::deserialize(d)?;
        match raw.as_str() {
            "created" | "created_at" => Ok(ThreadOrder::Created),
            _ => Ok(ThreadOrder::LastActivity),
        }
    }
}

pub(crate) mod group_counts_serde {
    use super::GroupCounts;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireCounts {
        total: u64,
        running: u64,
        needs_you: u64,
        unread: u64,
    }

    pub fn serialize<S: Serializer>(val: &GroupCounts, s: S) -> Result<S::Ok, S::Error> {
        WireCounts {
            total: val.total,
            running: val.running,
            needs_you: val.needs_you,
            unread: val.unread,
        }
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<GroupCounts, D::Error> {
        let w = WireCounts::deserialize(d)?;
        Ok(GroupCounts {
            total: w.total,
            running: w.running,
            needs_you: w.needs_you,
            unread: w.unread,
        })
    }
}

pub(crate) mod group_counts_opt_serde {
    use super::GroupCounts;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireCounts {
        total: u64,
        running: u64,
        needs_you: u64,
        unread: u64,
    }

    pub fn serialize<S: Serializer>(val: &Option<GroupCounts>, s: S) -> Result<S::Ok, S::Error> {
        val.map(|v| WireCounts {
            total: v.total,
            running: v.running,
            needs_you: v.needs_you,
            unread: v.unread,
        })
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<GroupCounts>, D::Error> {
        let opt = Option::<WireCounts>::deserialize(d)?;
        Ok(opt.map(|w| GroupCounts {
            total: w.total,
            running: w.running,
            needs_you: w.needs_you,
            unread: w.unread,
        }))
    }
}

pub(crate) mod fill_group_id_vec_serde {
    use super::FillGroupId;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireFillGroupId {
        host_id: String,
        node_id: Option<String>,
        group_key: String,
    }

    pub fn serialize<S: Serializer>(val: &[FillGroupId], s: S) -> Result<S::Ok, S::Error> {
        let wire: Vec<WireFillGroupId> = val
            .iter()
            .map(|id| WireFillGroupId {
                host_id: id.host_id.clone(),
                node_id: id.node_id.clone(),
                group_key: id.group_key.clone(),
            })
            .collect();
        wire.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<FillGroupId>, D::Error> {
        let wire = Vec::<WireFillGroupId>::deserialize(d)?;
        Ok(wire
            .into_iter()
            .map(|w| FillGroupId {
                host_id: w.host_id,
                node_id: w.node_id,
                group_key: w.group_key,
            })
            .collect())
    }
}
