//! Format 4. Only the leader's coordinator submits these commands. No transcript, credential
//! or lease is imported. A receipt represents a durable staging acknowledgement verified by
//! the coordinator on the authenticated replica channel before it submits the set.
use super::*;
use std::collections::BTreeSet;

mod inventory;
pub use inventory::HubInventory;
mod transition;

pub const HUB_ENTRY_VERSION: u16 = 4;

/// The digest of a receipt that stands for no copy at all. No archive hashes to it, so a machine
/// it names refuses to take over or install on every build. The owner uses it to let go of a
/// revision nobody will copy (#7510), because only [HubCommand::Clean] ends one and the format-4
/// apply rules are frozen. Read copies with [HubState::copies].
pub const HUB_NO_COPY_DIGEST: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HubCommand {
    Initialize {
        owner: String,
        node: u64,
        roster: BTreeMap<String, String>,
    },
    Assign {
        generation: u64,
        digest: String,
    },
    Reserve {
        generation: u64,
        machine: String,
        candidate: u64,
    },
    Roster {
        generation: u64,
        roster_revision: u64,
        roster: BTreeMap<String, String>,
    },
    Grant {
        grant: HubGrant,
    },
    ImportBegin {
        v: u16,
        grant: HubGrant,
        seal_digest: String,
        hashes: Vec<String>,
    },
    ImportBatch {
        v: u16,
        generation: u64,
        operation: String,
        digest: String,
        index: u32,
        data: String,
    },
    Dirty {
        dirty: HubDirty,
    },
    Clean {
        clean: HubClean,
    },
    Prepare {
        transfer: HubTransfer,
    },
    Abort {
        generation: u64,
        operation: String,
    },
    Commit {
        generation: u64,
        operation: String,
        digest: String,
        roster: BTreeMap<String, String>,
        main: String,
    },
    Installed {
        generation: u64,
        operation: String,
        digest: String,
    },
}

impl From<HubCommand> for Command {
    fn from(command: HubCommand) -> Self {
        Self::Hub {
            command: Box::new(command),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubGrant {
    pub generation: u64,
    pub operation: String,
    pub source: LineageId,
    pub destination: LineageId,
    pub machine: String,
    pub node: u64,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubDirty {
    pub generation: u64,
    pub previous_revision: u64,
    pub roster_revision: u64,
    pub operation: String,
    pub fence: u64,
    /// Exact receipt set for this revision. Empty means unprotected and cannot
    /// be cleaned until the owner reserves another revision with a receiver.
    pub replicas: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubReceipt {
    pub generation: u64,
    pub revision: u64,
    pub roster_revision: u64,
    pub operation: String,
    pub fence: u64,
    pub digest: String,
    pub replica: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubClean {
    pub receipts: Vec<HubReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubTransfer {
    pub generation: u64,
    pub roster_revision: u64,
    pub operation: String,
    pub source: String,
    pub target: String,
    pub pin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubPublication {
    pub operation: String,
    pub digest: String,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubState {
    pub v: u16,
    pub generation: u64,
    pub roster_revision: u64,
    pub owner: String,
    pub roster: BTreeMap<String, String>,
    /// Last removal revision by logical key. An explicit restore compares the current
    /// roster revision even when ownership moved after the removal.
    pub tombstones: BTreeMap<String, u64>,
    /// Logical key, even when the destination had to allocate a fresh physical ID.
    pub main: String,
    pub reservations: BTreeMap<String, u64>,
    pub revision: u64,
    pub dirty: Option<HubDirty>,
    pub clean: Option<HubClean>,
    pub transfer: Option<HubTransfer>,
    pub grant: Option<HubGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    import: Option<inventory::Stage>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    imports: BTreeMap<String, inventory::Cursor>,
    pub assignment: Option<String>,
    pub pinned: bool,
    pub publication: Option<HubPublication>,
    // Prevent a delayed grant/prepare from reviving a cancellation in this generation.
    cancelled: BTreeSet<String>,
}

fn segment(id: &str) -> bool {
    id.len() <= MAX_METADATA_STRING_BYTES
        && id.trim() == id
        && !id.chars().any(char::is_control)
        && pool::fields_ok(&[id], id)
}

fn machine_id(id: &str) -> bool {
    id != "local" && segment(id)
}

fn digest_ok(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn roster_ok(roster: &BTreeMap<String, String>, main: &str) -> bool {
    let mut seen = BTreeSet::new();
    roster.len() <= 256
        && roster.contains_key(main)
        && roster.iter().all(|(key, bot)| {
            key.len() <= MAX_METADATA_STRING_BYTES
                && key
                    .split_once('/')
                    .is_some_and(|(origin, id)| machine_id(origin) && segment(id))
                && segment(bot)
                && seen.insert(bot)
        })
}

impl HubState {
    /// The verified copies of the current revision.
    pub fn copies(&self) -> &[HubReceipt] {
        let clean = self.clean.as_ref().map_or(&[][..], |c| &c.receipts);
        if clean.iter().any(|r| r.digest == HUB_NO_COPY_DIGEST) {
            return &[];
        }
        clean
    }

    pub fn ready(&self) -> bool {
        self.v == 1
            && self.transfer.is_none()
            && self.publication.as_ref().is_none_or(|p| p.installed)
    }

    pub(super) fn bytes(&self) -> usize {
        serde_json::to_vec(self).map_or(usize::MAX, |b| {
            b.len()
                .saturating_add(8)
                .saturating_add(self.import.as_ref().map_or(0, |s| s.reserve as usize))
        })
    }

    fn answer(&self) -> Response {
        Response::HubApplied {
            generation: self.generation,
            roster_revision: self.roster_revision,
            revision: self.revision,
        }
    }
}

pub(super) fn refused(reason: &str) -> Response {
    Response::HubRefused {
        reason: reason.to_owned(),
    }
}

impl ControlState {
    pub(super) fn auto_allows(&self, cmd: &Command) -> bool {
        if !self.inventory_allows(cmd) {
            return false;
        }
        match cmd {
            Command::SetHome { machine } => {
                self.hub.is_none()
                    && machine_id(machine)
                    && self.home.as_ref().is_none_or(|m| m == machine)
            }
            Command::PoolMainClaim { machine, .. } => {
                self.pool.main.is_some()
                    || (self.home.as_ref() == Some(machine) && !self.pool_is_worker(machine))
            }
            Command::PoolMemberImport { .. } | Command::PoolPrimarySet { .. } => false,
            Command::PoolBrainAcquire { machine, node, .. } => self.hub.as_ref().is_some_and(|h| {
                h.ready() && h.owner == *machine && h.reservations.get(machine) == Some(node)
            }),
            Command::DesiredSet {
                key,
                expected,
                spec_json,
            } if key == POOL_FOUNDER_KEY => {
                expected.is_none() && spec_json.parse::<u64>().is_ok_and(|n| n != 0)
            }
            Command::DesiredSet { key, spec_json, .. } if key.starts_with("control/format/") => {
                spec_json == &HUB_ENTRY_VERSION.to_string()
            }
            Command::DesiredSet { key, .. }
                if key.starts_with("hub/") || key.starts_with("control/hub/") =>
            {
                false
            }
            Command::DesiredRemove { key, .. } => !["control/", "hub/", "pool/"]
                .iter()
                .any(|prefix| key.starts_with(prefix)),
            _ => true,
        }
    }

    pub(super) fn apply_hub(
        &mut self,
        index: u64,
        cmd: &HubCommand,
        members: &[(u64, &str, bool)],
    ) -> Response {
        if !self.lineage.is_auto() {
            return refused("manual record");
        }
        let next = match self.next_hub(cmd, members) {
            Ok(next) => next,
            Err(reason) => return refused(reason),
        };
        if self
            .hub
            .as_ref()
            .is_some_and(|h| h.import.is_some() && h.generation != next.generation)
        {
            return self.publish_import(index, next);
        }
        self.publish_hub(index, next)
    }

    fn publish_hub(&mut self, index: u64, next: HubState) -> Response {
        // Check the whole delta before publishing any of Home, the
        // primary, main claim and mapping. Existing lease history enforces the takeover wait.
        let publish = self
            .hub
            .as_ref()
            .is_none_or(|old| old.generation != next.generation);
        let mut added = next.bytes();
        let mut removed = self.hub.as_ref().map_or(0, HubState::bytes);
        let mut new_main = None;
        if publish {
            removed += self
                .pool
                .primary_machine
                .as_deref()
                .map_or(0, pool_brain::primary_bytes);
            added += pool_brain::primary_bytes(&next.owner);
            if self.hub.is_some() {
                let main = PoolMain {
                    bot_id: next.roster[&next.main].clone(),
                    machine: next.owner.clone(),
                    fence: index,
                    claimed_at_ms: self.clock_ms,
                };
                removed += self.home.as_deref().map_or(0, json_str_len)
                    + self.pool.main.as_ref().map_or(0, pool::pool_main_bytes);
                added += json_str_len(&next.owner) + pool::pool_main_bytes(&main);
                new_main = Some(main);
            }
        }
        if let Some(full) = self.check_budget(added.saturating_sub(removed)) {
            return full;
        }
        self.adjust_budget(added, removed);
        if publish {
            self.pool.primary_machine = Some(next.owner.clone());
            if let Some(main) = new_main {
                self.home = Some(next.owner.clone());
                self.pool.main = Some(main);
            }
        }
        let answer = next.answer();
        self.hub = Some(next);
        answer
    }
}

impl ControlState {
    pub(super) fn validate_hub_snapshot(self) -> std::io::Result<Self> {
        let Some(h) = &self.hub else {
            return Ok(self);
        };
        let ids: BTreeSet<_> = h.reservations.values().copied().collect();
        let valid =
            self.lineage.is_auto()
                && h.v == 1
                && h.generation > 0
                && h.roster_revision >= h.generation
                && self.home.as_ref() == Some(&h.owner)
                && self.pool.primary_machine.as_ref() == Some(&h.owner)
                && self.pool.main.as_ref().is_some_and(|m| {
                    m.machine == h.owner && h.roster.get(&h.main) == Some(&m.bot_id)
                })
                && roster_ok(&h.roster, &h.main)
                && h.tombstones.iter().all(|(k, v)| {
                    *v > 1
                        && *v <= h.roster_revision
                        && !h.roster.contains_key(k)
                        && k.len() <= MAX_METADATA_STRING_BYTES
                        && k.split_once('/').is_some_and(|(origin, id)| {
                            h.reservations.contains_key(origin) && segment(id)
                        })
                })
                && h.reservations.contains_key(&h.owner)
                && ids.len() == h.reservations.len()
                && !ids.contains(&0)
                && h.reservations.keys().all(|m| machine_id(m))
                && h.assignment.as_deref().is_none_or(digest_ok)
                && h.valid_inventory()
                && h.publication.is_some() == (h.generation > 1)
                && h.publication.as_ref().is_none_or(|p| {
                    segment(&p.operation)
                        && digest_ok(&p.digest)
                        && (p.installed
                            || (h.transfer.is_none() && h.dirty.is_none() && h.clean.is_none()))
                })
                && h.grant.as_ref().is_none_or(|g| {
                    g.generation == h.generation
                        && g.destination == self.lineage
                        && g.source.is_auto()
                        && g.source != self.lineage
                        && h.reservations.get(&g.machine) == Some(&g.node)
                        && h.operation_available(&g.operation)
                        && digest_ok(&g.digest)
                })
                && h.transfer.as_ref().is_none_or(|t| {
                    t.generation == h.generation
                        && t.roster_revision == h.roster_revision
                        && t.source == h.owner
                        && t.target != h.owner
                        && h.reservations.contains_key(&t.target)
                        && h.operation_available(&t.operation)
                })
                && h.dirty.as_ref().is_none_or(|d| {
                    h.clean.is_none()
                        && d.generation == h.generation
                        && d.roster_revision == h.roster_revision
                        && d.previous_revision.checked_add(1) == Some(h.revision)
                        && segment(&d.operation)
                        && (!d.replicas.is_empty() || h.transfer.is_none())
                        && d.replicas
                            .iter()
                            .all(|r| r != &h.owner && h.reservations.contains_key(r))
                })
                && h.clean.as_ref().is_none_or(|c| h.valid_clean(c))
                && self.estimated_bytes() <= MAX_STATE_BUDGET_BYTES;
        if !valid {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid automatic Hub snapshot",
            ));
        }
        Ok(self)
    }
}

impl HubState {
    fn valid_clean(&self, c: &HubClean) -> bool {
        let Some(first) = c.receipts.first() else {
            return false;
        };
        digest_ok(&first.digest)
            && segment(&first.operation)
            && c.receipts
                .windows(2)
                .all(|pair| pair[0].replica < pair[1].replica)
            && c.receipts.iter().all(|r| {
                r.generation == self.generation
                    && r.roster_revision == self.roster_revision
                    && r.revision == self.revision
                    && r.operation == first.operation
                    && r.digest == first.digest
                    && r.fence == first.fence
                    && r.replica != self.owner
                    && self.reservations.contains_key(&r.replica)
            })
    }
}
