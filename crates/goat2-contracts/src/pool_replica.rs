//! The Pool main bot's replica (W2-Pool, Step 4: stand-in replies): what the machine holding the
//! Pool's brain sends the other desktops of its Pool so one of them can answer for the main bot,
//! with its conversation and memory, once it takes the brain over.
//!
//! Peer wire only (`/mesh/rpc` `pool_replica_push`, capability `pool.replica/1`): no UI client
//! reads it, so it has no TypeScript binding. Every field is bounded ([`PoolReplica::validate`]);
//! a receiver refuses a replica outside the bounds before it looks at anything else.

use serde::{Deserialize, Serialize};

/// Replica format.
pub const POOL_REPLICA_VERSION: u32 = 1;
/// The most conversation messages a replica carries (the newest).
pub const POOL_REPLICA_MAX_MESSAGES: usize = 200;
/// The longest message text in bytes; a longer one is cut by the sender.
pub const POOL_REPLICA_MAX_MESSAGE_BYTES: usize = 16 * 1024;
/// All message texts together, in bytes.
pub const POOL_REPLICA_MAX_CONVERSATION_BYTES: usize = 512 * 1024;
/// The bot's notes file (`memory/bots/<botId>/MEMORY.md`), the size a notes write accepts.
pub const POOL_REPLICA_MAX_MEMORY_BYTES: usize = 256 * 1024;
/// Profile name, purpose and face fields.
pub const POOL_REPLICA_MAX_FIELD_BYTES: usize = 1024;
/// Standing bot instructions.
pub const POOL_REPLICA_MAX_INSTRUCTIONS_BYTES: usize = 64 * 1024;
/// Serialized proactive claim ledger (30-day firing/cause dedup horizon across failover).
pub const POOL_REPLICA_MAX_PROACTIVE_CLAIMS_BYTES: usize = 128 * 1024;
/// Ids (bot id, machine id) and timestamps.
pub const POOL_REPLICA_MAX_ID_BYTES: usize = 256;

/// One snapshot of the Pool's main bot, as the brain holder `machine` had it under `fence`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolReplica {
    /// [`POOL_REPLICA_VERSION`].
    pub v: u32,
    /// The Pool's main bot (its id on its own machine, the record's `pool.main.botId`).
    pub bot_id: String,
    /// The sending machine's id in the Pool record (its device id): must be the Pen-proved peer.
    pub machine: String,
    /// The brain lease fence the sender held when it built this (goat2-control
    /// `PoolBrainLease::fence`); the receiver confirms it is still the sender's live lease.
    pub fence: u64,
    /// Grows with every snapshot the sender builds under one fence.
    pub seq: u64,
    pub profile: PoolReplicaProfile,
    /// Oldest first.
    #[serde(default)]
    pub conversation: Vec<PoolReplicaMessage>,
    /// Older messages left out by the bounds.
    #[serde(default)]
    pub omitted_messages: u32,
    /// The bot's notes file as it is; None when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<String>,
    /// The notes file is not carried (larger than [`POOL_REPLICA_MAX_MEMORY_BYTES`], or the sender
    /// could not read it): unknown, never a deletion, so a receiver keeps the notes it has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub memory_omitted: bool,
    /// The revision of the sender's notes file as it is (`""` when it has none); None when the
    /// notes are omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_rev: Option<String>,
    /// From a stand-in: the `memoryRev` of the main bot's replica its notes were seeded from, so the
    /// main bot's machine knows whether its own notes changed since the stand-in got them. None when
    /// unknown (then both sides' lines are kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_base: Option<String>,
    /// Pre-emit proactive briefing/nudge claim ledger (`ProactiveClaimLog` JSON) replicated under
    /// the brain fence so a stand-in taking over after failover never duplicates an emission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proactive_claims: Option<String>,
}

/// What the person set for the main bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolReplicaProfile {
    pub name: String,
    /// Sent only to a receiver advertising pool.replica.work-machine/1. Older profiles are closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_work_machine_id: Option<String>,
    #[serde(default)]
    pub purpose: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<crate::BotFace>,
}

/// Who said a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolReplicaRole {
    /// The person (a human input of the bot's thread).
    Person,
    /// What the bot sent the person.
    Bot,
}

/// One message of the main bot's conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolReplicaMessage {
    pub role: PoolReplicaRole,
    pub text: String,
    /// RFC 3339 UTC, as the log line has it.
    pub at: String,
}

/// The receiver's answer to a push it took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolReplicaAck {
    /// False when the receiver already held this snapshot (nothing was written).
    pub applied: bool,
    /// The fence and seq of the replica the receiver holds now.
    pub fence: u64,
    pub seq: u64,
}

/// Why a replica is outside its bounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolReplicaInvalid {
    Version(u32),
    Field(&'static str),
    TooManyMessages(usize),
    MessageTooLarge(usize),
    ConversationTooLarge(usize),
    MemoryTooLarge(usize),
    ProactiveClaimsTooLarge(usize),
}

impl std::fmt::Display for PoolReplicaInvalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Version(v) => write!(f, "replica format {v} is not known here"),
            Self::Field(name) => write!(f, "replica field {name} is empty or too long"),
            Self::TooManyMessages(n) => write!(
                f,
                "replica carries {n} messages (at most {POOL_REPLICA_MAX_MESSAGES})"
            ),
            Self::MessageTooLarge(n) => write!(
                f,
                "a replica message has {n} bytes (at most {POOL_REPLICA_MAX_MESSAGE_BYTES})"
            ),
            Self::ConversationTooLarge(n) => write!(
                f,
                "the replica conversation has {n} bytes (at most {POOL_REPLICA_MAX_CONVERSATION_BYTES})"
            ),
            Self::MemoryTooLarge(n) => write!(
                f,
                "the replica memory has {n} bytes (at most {POOL_REPLICA_MAX_MEMORY_BYTES})"
            ),
            Self::ProactiveClaimsTooLarge(n) => write!(
                f,
                "the replica proactive claims have {n} bytes (at most {POOL_REPLICA_MAX_PROACTIVE_CLAIMS_BYTES})"
            ),
        }
    }
}

fn bounded(value: &str, max: usize, name: &'static str) -> Result<(), PoolReplicaInvalid> {
    if value.len() > max {
        return Err(PoolReplicaInvalid::Field(name));
    }
    Ok(())
}

fn id(value: &str, name: &'static str) -> Result<(), PoolReplicaInvalid> {
    if value.trim().is_empty() {
        return Err(PoolReplicaInvalid::Field(name));
    }
    bounded(value, POOL_REPLICA_MAX_ID_BYTES, name)
}

impl PoolReplica {
    /// Checks every bound.
    pub fn validate(&self) -> Result<(), PoolReplicaInvalid> {
        if self.v != POOL_REPLICA_VERSION {
            return Err(PoolReplicaInvalid::Version(self.v));
        }
        id(&self.bot_id, "botId")?;
        id(&self.machine, "machine")?;
        if self.fence == 0 {
            return Err(PoolReplicaInvalid::Field("fence"));
        }
        let p = &self.profile;
        if p.default_work_machine_id
            .as_deref()
            .is_some_and(|id| !crate::execution_machine::is_machine_node_id(id))
        {
            return Err(PoolReplicaInvalid::Field("profile.defaultWorkMachineId"));
        }
        if p.name.trim().is_empty() {
            return Err(PoolReplicaInvalid::Field("profile.name"));
        }
        bounded(&p.name, POOL_REPLICA_MAX_FIELD_BYTES, "profile.name")?;
        bounded(&p.purpose, POOL_REPLICA_MAX_FIELD_BYTES, "profile.purpose")?;
        if let Some(text) = &p.instructions {
            bounded(
                text,
                POOL_REPLICA_MAX_INSTRUCTIONS_BYTES,
                "profile.instructions",
            )?;
        }
        if let Some(face) = &p.face {
            bounded(&face.shape, POOL_REPLICA_MAX_FIELD_BYTES, "profile.face")?;
            bounded(&face.color, POOL_REPLICA_MAX_FIELD_BYTES, "profile.face")?;
        }
        if self.conversation.len() > POOL_REPLICA_MAX_MESSAGES {
            return Err(PoolReplicaInvalid::TooManyMessages(self.conversation.len()));
        }
        let mut total = 0usize;
        for m in &self.conversation {
            if m.text.len() > POOL_REPLICA_MAX_MESSAGE_BYTES {
                return Err(PoolReplicaInvalid::MessageTooLarge(m.text.len()));
            }
            bounded(&m.at, POOL_REPLICA_MAX_ID_BYTES, "conversation.at")?;
            total = total.saturating_add(m.text.len());
        }
        if total > POOL_REPLICA_MAX_CONVERSATION_BYTES {
            return Err(PoolReplicaInvalid::ConversationTooLarge(total));
        }
        if let Some(memory) = &self.memory
            && memory.len() > POOL_REPLICA_MAX_MEMORY_BYTES
        {
            return Err(PoolReplicaInvalid::MemoryTooLarge(memory.len()));
        }
        for (rev, name) in [
            (&self.memory_rev, "memoryRev"),
            (&self.memory_base, "memoryBase"),
        ] {
            if let Some(rev) = rev {
                bounded(rev, POOL_REPLICA_MAX_ID_BYTES, name)?;
            }
        }
        if let Some(claims) = &self.proactive_claims
            && claims.len() > POOL_REPLICA_MAX_PROACTIVE_CLAIMS_BYTES
        {
            return Err(PoolReplicaInvalid::ProactiveClaimsTooLarge(claims.len()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replica() -> PoolReplica {
        PoolReplica {
            v: POOL_REPLICA_VERSION,
            bot_id: "goat".into(),
            machine: "m-a".into(),
            fence: 7,
            seq: 1,
            profile: PoolReplicaProfile {
                default_work_machine_id: None,
                name: "GOAT".into(),
                purpose: String::new(),
                instructions: None,
                face: None,
            },
            conversation: vec![PoolReplicaMessage {
                role: PoolReplicaRole::Person,
                text: "hi".into(),
                at: "2026-12-10T00:00:00Z".into(),
            }],
            omitted_messages: 0,
            memory: Some("- Jun likes tea\n".into()),
            memory_omitted: false,
            memory_rev: Some("r1".into()),
            memory_base: None,
            proactive_claims: None,
        }
    }

    #[test]
    fn a_replica_round_trips_and_refuses_unknown_fields() {
        let r = replica();
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["botId"], "goat");
        assert_eq!(json["conversation"][0]["role"], "person");
        assert_eq!(
            serde_json::from_value::<PoolReplica>(json.clone()).unwrap(),
            r
        );
        let mut invalid = r;
        invalid.profile.default_work_machine_id = Some("bad id".into());
        assert_eq!(
            invalid.validate(),
            Err(PoolReplicaInvalid::Field("profile.defaultWorkMachineId"))
        );
        let mut extra = json;
        extra["surprise"] = serde_json::json!(1);
        assert!(serde_json::from_value::<PoolReplica>(extra).is_err());
    }

    #[test]
    fn every_bound_is_checked() {
        assert_eq!(replica().validate(), Ok(()));
        let mut r = replica();
        r.v = 2;
        assert_eq!(r.validate(), Err(PoolReplicaInvalid::Version(2)));
        let mut r = replica();
        r.machine = " ".into();
        assert_eq!(r.validate(), Err(PoolReplicaInvalid::Field("machine")));
        let mut r = replica();
        r.fence = 0;
        assert_eq!(r.validate(), Err(PoolReplicaInvalid::Field("fence")));
        let mut r = replica();
        r.conversation = vec![r.conversation[0].clone(); POOL_REPLICA_MAX_MESSAGES + 1];
        assert!(matches!(
            r.validate(),
            Err(PoolReplicaInvalid::TooManyMessages(_))
        ));
        let mut r = replica();
        r.conversation[0].text = "x".repeat(POOL_REPLICA_MAX_MESSAGE_BYTES + 1);
        assert!(matches!(
            r.validate(),
            Err(PoolReplicaInvalid::MessageTooLarge(_))
        ));
        let mut r = replica();
        let long = "x".repeat(POOL_REPLICA_MAX_MESSAGE_BYTES);
        r.conversation = (0..40)
            .map(|_| PoolReplicaMessage {
                role: PoolReplicaRole::Bot,
                text: long.clone(),
                at: "2026-12-10T00:00:00Z".into(),
            })
            .collect();
        assert!(matches!(
            r.validate(),
            Err(PoolReplicaInvalid::ConversationTooLarge(_))
        ));
        let mut r = replica();
        r.memory = Some("x".repeat(POOL_REPLICA_MAX_MEMORY_BYTES + 1));
        assert!(matches!(
            r.validate(),
            Err(PoolReplicaInvalid::MemoryTooLarge(_))
        ));
        let mut r = replica();
        r.profile.instructions = Some("x".repeat(POOL_REPLICA_MAX_INSTRUCTIONS_BYTES + 1));
        assert_eq!(
            r.validate(),
            Err(PoolReplicaInvalid::Field("profile.instructions"))
        );
    }
}
