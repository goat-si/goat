//! The solo's portable record. A grant commits the namespace and ordered chunk hashes before
//! any bytes arrive. Only Commit materializes those bytes into the destination's live indexes.
use super::*;
use sha2::{Digest, Sha256};

const VERSION: u16 = 1;
// Canonical JSON split only between code points. Double escaping a JSON fragment can at
// most double its size. Leave room for the envelope, operation and destination lineage.
const CHUNK: usize = 32 * 1024;
const MAX_BATCHES: usize = MAX_STATE_BUDGET_BYTES.div_ceil(CHUNK - 3);
type Checked<T> = Result<T, &'static str>;

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn namespace(source: &str, machine: &str) -> String {
    let key = serde_json::to_vec(&(source, machine)).expect("string tuple serializes");
    format!("imported/{}/", hash(&key))
}

fn root(seal: &str, prefix: &str, hashes: &[String]) -> String {
    hash(
        &serde_json::to_vec(&("goat2-inventory-v1", seal, prefix, hashes))
            .expect("strings serialize"),
    )
}

fn portable(key: &str) -> bool {
    !["pool/", "control/", "hub/", "imported/"]
        .iter()
        .any(|p| key.starts_with(p))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubInventory {
    v: u16,
    source: String,
    machine: String,
    roster: BTreeSet<String>,
    main: String,
    placements: BTreeMap<String, PortablePlacement>,
    desired: BTreeMap<String, String>,
    schedules: BTreeMap<String, Vec<Receipt>>,
    fired_through: BTreeMap<String, String>,
    inbox: BTreeMap<String, InboxEntry>,
    inbox_next_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PortablePlacement {
    next_attempt: u64,
    attempts: Vec<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Outcome {
    attempt: u64,
    target: String,
    payload_json: String,
    state: AttemptState,
    thread_id: Option<String>,
    run_id: Option<String>,
    rerun_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    firing_id: String,
    occurrence: String,
    dispatch: Dispatch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Stage {
    v: u16,
    prefix: String,
    seal_digest: String,
    hashes: Vec<String>,
    chunks: Vec<String>,
    /// Extra space needed when the shorter source IDs expand into destination keys.
    pub(super) reserve: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Cursor {
    seq: u64,
    index: u64,
}

impl ControlState {
    /// These indexes are record-wide. Only a never-joined solo with its own complete roster
    /// has unambiguous ownership. The pool, membership and format keys are local authority.
    pub fn export_hub_inventory(&self) -> Result<HubInventory, String> {
        let h = self.hub.as_ref().ok_or("missing Hub")?;
        if !self.lineage.is_auto()
            || !h.ready()
            || h.assignment.is_some()
            || h.reservations.len() != 1
            || h.generation != 1
            || !h.imports.is_empty()
        {
            return Err("inventory source is not an independent solo".into());
        }
        let inventory = HubInventory {
            v: VERSION,
            source: self.lineage.id.clone(),
            machine: h.owner.clone(),
            roster: h.roster.keys().cloned().collect(),
            main: h.main.clone(),
            placements: self
                .placements
                .iter()
                .map(|(k, p)| {
                    (
                        k.clone(),
                        PortablePlacement {
                            next_attempt: p.next_attempt,
                            attempts: p
                                .attempts
                                .iter()
                                .map(|a| Outcome {
                                    attempt: a.attempt,
                                    target: a.target.clone(),
                                    payload_json: a.payload_json.clone(),
                                    state: a.state,
                                    thread_id: a.thread_id.clone(),
                                    run_id: a.run_id.clone(),
                                    rerun_by: a.rerun_by.clone(),
                                })
                                .collect(),
                        },
                    )
                })
                .collect(),
            desired: self
                .desired
                .iter()
                .filter(|(k, _)| portable(k))
                .map(|(k, d)| (k.clone(), d.spec_json.clone()))
                .collect(),
            schedules: self
                .schedules
                .iter()
                .map(|(k, fs)| {
                    (
                        k.clone(),
                        fs.iter()
                            .map(|f| Receipt {
                                firing_id: f.firing_id.clone(),
                                occurrence: f.occurrence.clone(),
                                dispatch: f.dispatch,
                            })
                            .collect(),
                    )
                })
                .collect(),
            fired_through: self.fired_through.clone(),
            inbox: self.inbox.clone(),
            inbox_next_seq: self.inbox_next_seq,
        };
        inventory.validate()?;
        Ok(inventory)
    }

    /// Before retirement, exercise the same grant, staging and live-state budget checks
    /// without touching the record. A partial retry reuses the committed prefix.
    pub fn check_hub_import(
        &self,
        grant: &HubGrant,
        inventory: &HubInventory,
        seal_digest: &str,
    ) -> Result<(), String> {
        let mut copy = self.clone();
        for cmd in inventory.import_commands(grant, seal_digest)? {
            if !matches!(copy.apply_hub(1, &cmd, &[]), Response::HubApplied { .. }) {
                return Err("Hub inventory staging refused".into());
            }
        }
        let mut h = copy.hub.take().ok_or("missing Hub")?;
        h.import = None;
        copy.merge_inventory(inventory, &mut h, 1)?;
        copy.hub = Some(h);
        if copy.recompute_estimated_bytes() > MAX_STATE_BUDGET_BYTES {
            return Err("Hub inventory exceeds state budget".into());
        }
        Ok(())
    }
}

impl HubInventory {
    pub fn mapped_id(&self, id: &str) -> String {
        namespace(&self.source, &self.machine) + id
    }

    /// A local-only schedule may carry the same label as a placement. Scope
    /// references by their typed record, never by scanning arbitrary user text.
    pub fn schedule_reference(&self, id: &str) -> Option<String> {
        (self.schedules.contains_key(id) || self.fired_through.contains_key(id))
            .then(|| self.mapped_id(id))
    }

    pub fn placement_reference(&self, id: &str) -> Option<String> {
        self.placements.contains_key(id).then(|| self.mapped_id(id))
    }

    // Preserve recorded launch bytes for reconciliation. Rewrite only declared references
    // in desired definitions. Reject embedded control authority even inside a nested object.
    fn definition(&self, raw: &str, destination: Option<&HubState>) -> Checked<String> {
        use serde_json::Value;
        let mut json: Value = serde_json::from_str(raw).map_err(|_| "invalid inventory JSON")?;
        let mut stack = vec![&mut json];
        let mut changed = false;
        while let Some(value) = stack.pop() {
            match value {
                Value::Array(items) => stack.extend(items),
                Value::Object(fields) => {
                    for (name, item) in fields {
                        let name = name.replace('_', "").to_ascii_lowercase();
                        match name.as_str() {
                            "authority" | "permit" | "permits" | "lease" | "leases" | "vote"
                            | "votes" | "generation" | "clockms" | "leaderclockms" | "ttlms"
                            | "expiresatms" | "token" | "fence" | "brainfence" | "ownerfence" => {
                                return Err("nonportable inventory authority");
                            }
                            "botid" if !item.is_null() => {
                                let id = item.as_str().ok_or("invalid inventory bot")?;
                                let key = pool_member_key(&self.machine, id);
                                if !self.roster.contains(&key) {
                                    return Err("inventory bot outside roster");
                                }
                                if let Some(h) = destination
                                    && h.owner == self.machine
                                {
                                    let physical =
                                        h.roster.get(&key).ok_or("missing inventory bot")?;
                                    *item = Value::String(physical.clone());
                                    changed = true;
                                }
                            }
                            "taskid" | "firingid" | "ownerkey" | "requestid" | "itemid"
                                if destination.is_some() && !item.is_null() =>
                            {
                                let id = item.as_str().ok_or("invalid inventory reference")?;
                                *item = Value::String(self.mapped_id(id));
                                changed = true;
                            }
                            _ => stack.push(item),
                        }
                    }
                }
                _ => {}
            }
        }
        if !changed {
            return Ok(raw.to_owned());
        }
        json.sort_all_objects();
        let spec = serde_json::to_string(&json).map_err(|_| "invalid mapped definition")?;
        if spec.len() > MAX_INLINE_PAYLOAD_BYTES {
            return Err("mapped definition too large");
        }
        Ok(spec)
    }

    fn validate(&self) -> Checked<()> {
        let id = |s: &str| {
            !s.trim().is_empty()
                && s.len() <= MAX_METADATA_STRING_BYTES
                && !s.chars().any(char::is_control)
        };
        if self.v != VERSION
            || !segment(&self.source)
            || !machine_id(&self.machine)
            || !self.roster.contains(&self.main)
            || self.roster.iter().any(|key| {
                !key.split_once('/')
                    .is_some_and(|(origin, bot)| origin == self.machine && segment(bot))
            })
            || self
                .desired
                .iter()
                .any(|(k, v)| !portable(k) || !id(k) || v.len() > MAX_INLINE_PAYLOAD_BYTES)
            || self
                .fired_through
                .iter()
                .any(|(k, v)| !id(k) || !canonical_occurrence(v))
        {
            return Err("invalid inventory header or definition");
        }
        for spec in self.desired.values() {
            self.definition(spec, None)?;
        }
        let mut ids = BTreeSet::new();
        for (k, rows) in &self.schedules {
            let mut times = BTreeSet::new();
            if !id(k)
                || rows.iter().any(|f| {
                    !id(&f.firing_id)
                        || !ids.insert(&f.firing_id)
                        || !canonical_occurrence(&f.occurrence)
                        || !times.insert(&f.occurrence)
                })
            {
                return Err("invalid inventory receipt");
            }
        }
        for (k, p) in &self.placements {
            let mut prev = 0;
            if !id(k) || p.next_attempt == u64::MAX {
                return Err("invalid inventory counter");
            }
            for a in &p.attempts {
                if a.attempt <= prev
                    || a.attempt > p.next_attempt
                    || !id(&a.target)
                    || a.payload_json.len() > MAX_INLINE_PAYLOAD_BYTES
                    || [&a.thread_id, &a.run_id, &a.rerun_by]
                        .into_iter()
                        .flatten()
                        .any(|s| !id(s))
                    || (a.state == AttemptState::Started && a.thread_id.is_none())
                {
                    return Err("invalid inventory placement");
                }
                self.definition(&a.payload_json, None)?;
                prev = a.attempt;
            }
        }
        let mut seqs = BTreeSet::new();
        if self.inbox_next_seq == u64::MAX
            || self.inbox.iter().any(|(k, e)| {
                !id(k)
                    || !id(&e.machine)
                    || !id(&e.kind)
                    || e.thread_id.as_ref().is_some_and(|t| !id(t))
                    || e.seq == 0
                    || e.seq > self.inbox_next_seq
                    || !seqs.insert(e.seq)
            })
        {
            return Err("invalid inventory inbox");
        }
        Ok(())
    }

    fn chunks(&self, seal: &str) -> Checked<(String, Vec<String>, Vec<String>)> {
        self.validate()?;
        if !digest_ok(seal) {
            return Err("invalid seal digest");
        }
        let json = serde_json::to_string(self).map_err(|_| "invalid inventory")?;
        if json.len() > MAX_STATE_BUDGET_BYTES {
            return Err("inventory exceeds budget");
        }
        let mut bytes = json.as_str();
        let mut chunks = Vec::new();
        while !bytes.is_empty() {
            let mut end = bytes.len().min(CHUNK);
            while !bytes.is_char_boundary(end) {
                end -= 1;
            }
            chunks.push(bytes[..end].to_owned());
            bytes = &bytes[end..];
        }
        let hashes: Vec<_> = chunks.iter().map(|s| hash(s.as_bytes())).collect();
        Ok((root(seal, &self.mapped_id(""), &hashes), hashes, chunks))
    }

    pub fn grant_digest(&self, seal_digest: &str) -> Result<String, String> {
        Ok(self.chunks(seal_digest)?.0)
    }

    pub fn import_commands(
        &self,
        grant: &HubGrant,
        seal_digest: &str,
    ) -> Result<Vec<HubCommand>, String> {
        let (digest, hashes, chunks) = self.chunks(seal_digest)?;
        if !grant.source.is_auto()
            || self.source != grant.source.id
            || self.machine != grant.machine
            || grant.digest != digest
        {
            return Err("inventory grant mismatch".into());
        }
        let mut cmds = vec![HubCommand::ImportBegin {
            v: VERSION,
            grant: grant.clone(),
            seal_digest: seal_digest.into(),
            hashes,
        }];
        cmds.extend(
            chunks
                .into_iter()
                .enumerate()
                .map(|(i, data)| HubCommand::ImportBatch {
                    v: VERSION,
                    generation: grant.generation,
                    operation: grant.operation.clone(),
                    digest: digest.clone(),
                    index: i as u32,
                    data,
                }),
        );
        Ok(cmds)
    }
}

impl Stage {
    fn header_ok(&self, g: &HubGrant) -> bool {
        self.v == VERSION
            && self.prefix == namespace(&g.source.id, &g.machine)
            && digest_ok(&self.seal_digest)
            && (1..=MAX_BATCHES).contains(&self.hashes.len())
            && self.hashes.iter().all(|h| digest_ok(h))
            && root(&self.seal_digest, &self.prefix, &self.hashes) == g.digest
    }

    fn chunk_ok(&self, i: usize, data: &str) -> bool {
        !data.is_empty()
            && data.len() <= CHUNK
            && !data.bytes().any(|b| b < 0x20)
            && (i + 1 == self.hashes.len() || data.len() >= CHUNK - 3)
            && self
                .hashes
                .get(i)
                .is_some_and(|h| *h == hash(data.as_bytes()))
    }

    fn decode(&self, g: &HubGrant) -> Checked<HubInventory> {
        if self.chunks.len() != self.hashes.len() || !self.header_ok(g) {
            return Err("incomplete inventory");
        }
        let inventory: HubInventory =
            serde_json::from_str(&self.chunks.concat()).map_err(|_| "invalid inventory")?;
        let (digest, _, canonical) = inventory.chunks(&self.seal_digest)?;
        if digest != g.digest
            || canonical != self.chunks
            || inventory.source != g.source.id
            || inventory.machine != g.machine
        {
            return Err("inventory digest mismatch");
        }
        Ok(inventory)
    }
}

impl HubState {
    pub(super) fn begin_import(&mut self, cmd: &HubCommand, retry: bool) -> Checked<()> {
        let HubCommand::ImportBegin {
            v,
            grant,
            seal_digest,
            hashes,
        } = cmd
        else {
            return if self.import.is_none() {
                Ok(())
            } else {
                Err("inventory required")
            };
        };
        let stage = Stage {
            v: *v,
            prefix: namespace(&grant.source.id, &grant.machine),
            seal_digest: seal_digest.clone(),
            hashes: hashes.clone(),
            chunks: Vec::new(),
            reserve: 0,
        };
        if !stage.header_ok(grant)
            || (retry
                && !self.import.as_ref().is_some_and(|old| {
                    old.prefix == stage.prefix
                        && old.seal_digest == stage.seal_digest
                        && old.hashes == stage.hashes
                }))
        {
            return Err("inventory reservation conflict");
        }
        if !retry {
            self.import = Some(stage);
        }
        Ok(())
    }

    pub(super) fn import_batch(&mut self, state: &ControlState, cmd: &HubCommand) -> Checked<()> {
        let HubCommand::ImportBatch {
            v,
            generation,
            operation,
            digest,
            index,
            data,
        } = cmd
        else {
            return Err("invalid inventory command");
        };
        let g = self.grant.as_ref().ok_or("missing inventory grant")?;
        let stage = self
            .import
            .as_mut()
            .ok_or("missing inventory reservation")?;
        let i = *index as usize;
        if *v != VERSION
            || *generation != g.generation
            || *operation != g.operation
            || *digest != g.digest
            || i > stage.chunks.len()
            || !stage.chunk_ok(i, data)
        {
            return Err("invalid inventory batch");
        }
        if i == stage.chunks.len() {
            stage.chunks.push(data.clone());
            if stage.chunks.len() == stage.hashes.len() {
                let inventory = stage.decode(g)?;
                // Verify collisions and charge the larger of staged and live state before
                // acknowledging the last batch. Concurrent writes cannot spend that delta.
                let mut preview = state.clone();
                let mut h = preview.hub.take().ok_or("missing Hub")?;
                h.import = None;
                let before = preview.recompute_estimated_bytes();
                preview.merge_inventory(&inventory, &mut h, u64::MAX)?;
                let growth = preview.recompute_estimated_bytes() - before + h.bytes();
                let reserve = growth.saturating_sub(self.bytes());
                self.import.as_mut().ok_or("missing inventory")?.reserve =
                    u32::try_from(reserve).map_err(|_| "inventory exceeds budget")?;
            }
        } else if stage.chunks[i] != *data {
            return Err("conflicting inventory replay");
        }
        Ok(())
    }

    pub(super) fn import_complete(&self) -> bool {
        self.import
            .as_ref()
            .is_none_or(|s| s.chunks.len() == s.hashes.len())
    }

    pub(super) fn valid_inventory(&self) -> bool {
        self.imports.iter().all(|(p, c)| {
            c.index > 0
                && c.seq < u64::MAX
                && p.strip_prefix("imported/")
                    .and_then(|p| p.strip_suffix('/'))
                    .is_some_and(digest_ok)
        }) && self.import.as_ref().is_none_or(|s| {
            self.grant.as_ref().is_some_and(|g| {
                s.header_ok(g)
                    && s.chunks.len() <= s.hashes.len()
                    && s.chunks.iter().enumerate().all(|(i, d)| s.chunk_ok(i, d))
                    && if self.import_complete() {
                        s.decode(g).is_ok()
                    } else {
                        self.transfer.is_none()
                    }
            })
        })
    }
}

impl ControlState {
    pub(super) fn publish_import(&mut self, index: u64, mut next: HubState) -> Response {
        let mut copy = self.clone();
        let Some(old) = copy.hub.as_mut() else {
            return refused("missing Hub");
        };
        let (Some(stage), Some(g)) = (old.import.take(), old.grant.as_ref()) else {
            return refused("missing inventory grant");
        };
        let inventory = match stage.decode(g) {
            Ok(i) => i,
            Err(reason) => return refused(reason),
        };
        if !next.roster.keys().eq(&inventory.roster) || next.main != inventory.main {
            return refused("inventory roster mismatch");
        }
        if let Err(reason) = copy.merge_inventory(&inventory, &mut next, index) {
            return refused(reason);
        }
        copy.cached_bytes.clear();
        let response = copy.publish_hub(index, next);
        if matches!(response, Response::HubApplied { .. }) {
            *self = copy;
        }
        response
    }

    pub(super) fn inventory_allows(&self, cmd: &Command) -> bool {
        let Some(h) = self.hub.as_ref() else {
            return true;
        };
        let reserved = |id: &str| h.import.as_ref().is_some_and(|s| id.starts_with(&s.prefix));
        let key = match cmd {
            Command::PlacementResolve { owner_key, .. }
            | Command::PlacementStarted { owner_key, .. }
            | Command::PlacementNotStarted { owner_key, .. }
            | Command::PlacementRunAgain { owner_key, .. } => owner_key,
            Command::ScheduleFire {
                task_id, firing_id, ..
            } if !reserved(firing_id) => task_id,
            Command::ScheduleFire { .. } => return false,
            Command::ScheduleReceipt { firing_id, .. } => firing_id,
            Command::InboxPut { item_id, .. }
                if self.inbox_next_seq == u64::MAX && !self.inbox.contains_key(item_id) =>
            {
                return false;
            }
            Command::InboxPut { item_id, .. } | Command::InboxRemove { item_id } => item_id,
            Command::DesiredSet { key, .. } | Command::DesiredRemove { key, .. } => key,
            _ => return true,
        };
        if reserved(key) {
            return false;
        }
        let Some((_, cursor)) = h.imports.iter().find(|(p, _)| key.starts_with(*p)) else {
            return true;
        };
        if !h.ready() {
            return false;
        }
        match cmd {
            Command::PlacementResolve { .. } => {
                if self
                    .placements
                    .get(key)
                    .is_some_and(|p| p.next_attempt == u64::MAX)
                {
                    return false;
                }
            }
            Command::ScheduleFire { occurrence, .. } => {
                // Idempotent reads still return the original receipt or prune watermark.
                if self.fired_through.get(key).is_some_and(|w| occurrence <= w)
                    || self
                        .schedules
                        .get(key)
                        .is_some_and(|fs| fs.iter().any(|f| f.occurrence == *occurrence))
                {
                    return true;
                }
            }
            _ => return true,
        }
        // Fenced settlements and an explicit RunAgain decision can release the hold.
        if let Some(p) = self.placements.get(key)
            && (p.attempts.last().map_or(0, |a| a.attempt) < p.next_attempt
                || p.attempts.iter().any(|a| {
                    a.fence <= cursor.index
                        && a.state == AttemptState::Unknown
                        && a.rerun_by.is_none()
                }))
        {
            return false;
        }
        !self.schedules.get(key).is_some_and(|rows| {
            rows.iter().any(|f| {
                f.fence <= cursor.index
                    && matches!(f.dispatch, Dispatch::Unknown | Dispatch::Dispatching)
            })
        })
    }

    fn merge_inventory(&mut self, inv: &HubInventory, h: &mut HubState, index: u64) -> Checked<()> {
        let prefix = inv.mapped_id("");
        let mapped = |key: &str| format!("{prefix}{key}");
        let previous = h.imports.get(&prefix);
        if previous.is_none()
            && (self
                .placements
                .keys()
                .chain(self.schedules.keys())
                .chain(self.fired_through.keys())
                .chain(self.desired.keys())
                .chain(self.inbox.keys())
                .any(|k| k.starts_with(&prefix))
                || self
                    .schedules
                    .values()
                    .flatten()
                    .any(|f| f.firing_id.starts_with(&prefix)))
        {
            return Err("occupied inventory namespace");
        }
        for (k, w) in &inv.fired_through {
            let through = self.fired_through.entry(mapped(k)).or_default();
            if *through < *w {
                *through = w.clone();
            }
        }
        let mut ids: BTreeSet<_> = self
            .schedules
            .values()
            .flatten()
            .map(|f| f.firing_id.clone())
            .collect();
        for (k, rows) in &inv.schedules {
            let target = self.schedules.entry(mapped(k)).or_default();
            let mut times: BTreeMap<_, _> = target
                .iter()
                .map(|f| (f.occurrence.clone(), (f.firing_id.clone(), f.dispatch)))
                .collect();
            for f in rows {
                let firing_id = mapped(&f.firing_id);
                if let Some((id, dispatch)) = times.get(&f.occurrence) {
                    if *id != firing_id || *dispatch != f.dispatch {
                        return Err("conflicting firing receipt");
                    }
                    continue;
                }
                if !ids.insert(firing_id.clone()) {
                    return Err("conflicting request identity");
                }
                times.insert(f.occurrence.clone(), (firing_id.clone(), f.dispatch));
                target.push(Firing {
                    firing_id,
                    occurrence: f.occurrence.clone(),
                    dispatch: f.dispatch,
                    fence: index,
                    fired_at_ms: self.clock_ms,
                });
            }
            target.sort_by(|a, b| b.occurrence.cmp(&a.occurrence));
        }
        for (k, p) in &inv.placements {
            let target = self.placements.entry(mapped(k)).or_default();
            target.next_attempt = target.next_attempt.max(p.next_attempt);
            let mut attempts: BTreeMap<_, _> =
                target.attempts.drain(..).map(|a| (a.attempt, a)).collect();
            for a in &p.attempts {
                let mut row = Attempt {
                    attempt: a.attempt,
                    fence: index,
                    issued_at_ms: self.clock_ms,
                    target: a.target.clone(),
                    payload_json: a.payload_json.clone(),
                    state: a.state,
                    thread_id: a.thread_id.clone(),
                    run_id: a.run_id.clone(),
                    rerun_by: a.rerun_by.clone(),
                };
                if let Some(old) = attempts.get(&a.attempt) {
                    row.fence = old.fence;
                    row.issued_at_ms = old.issued_at_ms;
                    if old != &row {
                        return Err("conflicting placement outcome");
                    }
                } else {
                    attempts.insert(a.attempt, row);
                }
            }
            target.attempts = attempts.into_values().collect();
        }
        for (k, spec) in &inv.desired {
            let spec = inv.definition(spec, Some(h))?;
            let desired = self.desired.entry(mapped(k)).or_insert_with(|| Desired {
                spec_json: spec.clone(),
                generation: index,
            });
            if desired.spec_json != spec {
                return Err("conflicting desired definition");
            }
        }
        let last = previous.map_or(0, |c| c.seq);
        let base = self.inbox_next_seq;
        self.inbox_next_seq = base
            .checked_add(inv.inbox_next_seq.saturating_sub(last))
            .filter(|n| *n < u64::MAX)
            .ok_or("inventory cursor exhausted")?;
        for (k, e) in &inv.inbox {
            let key = mapped(k);
            if let Some(old) = self.inbox.get(&key) {
                if old.machine != e.machine || old.kind != e.kind || old.thread_id != e.thread_id {
                    return Err("conflicting inbox receipt");
                }
            } else if e.seq > last {
                self.inbox.insert(
                    key,
                    InboxEntry {
                        seq: base + (e.seq - last),
                        ..e.clone()
                    },
                );
            }
        }
        h.imports.insert(
            prefix,
            Cursor {
                seq: last.max(inv.inbox_next_seq),
                index,
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
