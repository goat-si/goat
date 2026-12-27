use super::*;
use goat2_control::state::HubInventory;

/// [archive::export_solo] behind the same backoff as a Hub copy's export: a failing solo export
/// must not re-read every conversation on each coordinator pass. A conversation mid-turn is a
/// cheap refusal that does not extend the wait.
async fn export_solo(host: &Host, roster: &Roster, inventory: &HubInventory) -> Outcome<Vec<u8>> {
    archive::ready(host, roster)?;
    let gates = gates(host)?;
    if let Some(error) = gates.solo.wait(roster) {
        return Err(error);
    }
    let exported = archive::export_solo(host, roster, inventory).await;
    gates.solo.record(roster.clone(), &exported);
    exported
}

/// Small enough for one authenticated formation RPC. Quorum storage uses
/// bounded ImportBatch entries verified by the state machine instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bot::auto_hub) struct Adoption {
    pub grant: HubGrant,
    pub inventory: HubInventory,
    pub seal_digest: String,
}

impl std::ops::Deref for Adoption {
    type Target = HubGrant;
    fn deref(&self) -> &HubGrant {
        &self.grant
    }
}

const SEALED: &str = "adoption";

// Never alter the identities in a collision map or the bytes of an effect
// claim. Refuse the inventory if the source would have to redact a field.
fn portable_inventory(host: &Host, inventory: &HubInventory) -> Outcome<()> {
    let encoded = serde_json::to_string(inventory).map_err(|_| "invalid control inventory")?;
    let filtered = goat2_secret_redaction::redact_text(&host.approval_values().redact(&encoded));
    require(
        encoded == filtered,
        "control inventory needs local reconciliation",
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Seal {
    source: LineageId,
    destination: LineageId,
    generation: u64,
    operation: String,
    machine: String,
    node: u64,
    applied: u64,
    pub(super) rank: rank::Rank,
    revision: u64,
    roster_revision: u64,
    fence: u64,
    pub(super) roster: Roster,
    pub(super) main: String,
    body_hash: String,
}

impl Seal {
    fn grant(&self, inventory: HubInventory) -> Outcome<Adoption> {
        let seal_digest = hash(&encode(&("goat2-hub-adoption-v1", self))?);
        let grant = HubGrant {
            generation: self.generation,
            operation: self.operation.clone(),
            source: self.source.clone(),
            destination: self.destination.clone(),
            machine: self.machine.clone(),
            node: self.node,
            digest: inventory.grant_digest(&seal_digest)?,
        };
        let offer = Adoption {
            grant,
            inventory,
            seal_digest,
        };
        require(
            encode(&offer)?.len() <= goat2_host_peer::rpc::FLEET_HUB_MAX_BYTES - CHUNK,
            "Hub control inventory exceeds peer budget",
        )?;
        Ok(offer)
    }
}

async fn sealed(host: &Host, operation: &str) -> Outcome<(Seal, HubInventory, Vec<u8>)> {
    let op = operation.to_owned();
    let (meta, body) = spool(host, move |db| db.load(SEALED, &op)).await?;
    let (s, inventory): (Seal, HubInventory) =
        serde_json::from_slice(&meta).map_err(|_| "invalid Hub seal")?;
    require(
        s.operation == operation && s.body_hash == hash(&body),
        "corrupt Hub seal",
    )?;
    Ok((s, inventory, body))
}

pub(in crate::bot::auto_hub) async fn seal(
    host: &Host,
    destination: LineageId,
    generation: u64,
    node: u64,
    operation: &str,
) -> Outcome<Adoption> {
    let gates = gates(host)?;
    let _guard = gates
        .writes
        .try_write()
        .map_err(|_| "Hub still has writers")?;
    let v = View::read(host).await?;
    v.require_leader()?;
    active_roster(host, &v.hub)?;
    require(
        v.me == v.hub.owner
            && v.hub.ready()
            && v.hub.assignment.is_none()
            && v.hub.reservations.len() == 1
            && v.voters.len() == 1
            && v.members.len() == 1
            && destination.is_auto()
            && destination != *v.node.lineage()
            && generation > 0
            && node > 0
            && !operation.is_empty()
            && operation.len() <= 128,
        "invalid solo adoption",
    )?;
    let op = operation.to_owned();
    if spool(host, move |db| db.meta(SEALED, &op)).await?.is_some() {
        let (saved, inventory, _) = sealed(host, operation).await?;
        require(
            saved.destination == destination
                && saved.generation == generation
                && saved.node == node
                && saved.machine == v.me
                && saved.source == *v.node.lineage(),
            "conflicting Hub grant request",
        )?;
        portable_inventory(host, &inventory)?;
        return saved.grant(inventory);
    }
    // A fresh or restarted solo can enter the drain before its keeper ran.
    // Confirm the sole voter's seal under a quorum lease without resuming writes
    // or publishing a cached execution permit to the process.
    let fence = if let Some(fence) = v.fence {
        fence
    } else {
        require(
            host.bot_runtime().bot_writes_frozen(host),
            "solo admission is open",
        )?;
        let cmd = goat2_control::Command::PoolBrainAcquire {
            machine: v.me.clone(),
            node: v.node.id(),
            wall_ms: v.node.now_ms(),
            ttl_ms: crate::bot::pool_brain::BRAIN_TTL_MS,
            waited_ms: 0,
        };
        match v
            .node
            .propose(cmd)
            .await
            .map_err(|_| "solo Hub unavailable")?
            .1
        {
            Response::PoolBrain {
                granted: true,
                lease,
            } if lease.holder_machine == v.me => lease.fence,
            _ => return Err("solo Hub fence missing".into()),
        }
    };
    live(&v, fence).await?;
    let inventory = v.node.read(|s| s.export_hub_inventory()).await?;
    portable_inventory(host, &inventory)?;
    let body = export_solo(host, &v.hub.roster, &inventory).await?;
    capacity(host, body.len())?;
    live(&v, fence).await?;
    let applied = host
        .control_plane()
        .health_snapshot()
        .await
        .last_applied_index
        .ok_or("missing solo applied index")?;
    let s = Seal {
        source: v.node.lineage().clone(),
        destination,
        generation,
        operation: operation.to_owned(),
        machine: v.me,
        node,
        applied,
        rank: rank::activity(host, v.hub.roster.clone()).await?,
        revision: v.hub.revision,
        roster_revision: v.hub.roster_revision,
        fence,
        roster: v.hub.roster,
        main: v.hub.main,
        body_hash: hash(&body),
    };
    let grant = s.grant(inventory.clone())?;
    let roster = archive::verify_replica(host, &format!("seal-{}", &grant.digest), &body).await?;
    require(roster.keys().eq(s.roster.keys()), "solo inventory mismatch")?;
    spool(host, move |db| {
        db.save(SEALED, &s.operation, &encode(&(&s, inventory))?, &body)
    })
    .await?;
    Ok(grant)
}

pub(in crate::bot::auto_hub) async fn verify_grant(host: &Host, grant: &Adoption) -> Outcome<()> {
    let v = View::read(host).await?;
    let (s, inventory, body) = sealed(host, &grant.operation).await?;
    portable_inventory(host, &inventory)?;
    require(
        v.me == grant.machine
            && v.node.lineage() == &grant.source
            && v.hub.owner == v.me
            && v.hub.ready()
            && v.hub.assignment.is_none()
            && v.members.len() == 1
            && v.hub.roster == s.roster
            && v.hub.revision == s.revision
            && v.hub.roster_revision == s.roster_revision
            && inventory == v.node.read(|s| s.export_hub_inventory()).await?
            && export_solo(host, &s.roster, &inventory).await? == body
            && &s.grant(inventory)? == grant,
        "Hub grant does not match frozen solo",
    )?;
    let key = grant.operation.clone();
    let receipt = encode(&grant.grant)?;
    spool(host, move |db| db.save("verified", &key, b"v1", &receipt)).await
}

pub(in crate::bot::auto_hub) async fn grant(
    host: &Host,
    peer: &str,
    grant: Adoption,
) -> Outcome<()> {
    let v = View::read(host).await?;
    require(
        peer == grant.machine
            && v.node.lineage() == &grant.destination
            && !v.hub.pinned
            && (!v.members.contains(peer) || v.hub.grant.as_ref() == Some(&grant.grant)),
        "wrong incoming Hub identity",
    )?;
    v.require_leader()?;
    v.node
        .read(|s| s.check_hub_import(&grant.grant, &grant.inventory, &grant.seal_digest))
        .await?;
    let commands = grant
        .inventory
        .import_commands(&grant.grant, &grant.seal_digest)?;
    require(!commands.is_empty(), "empty Hub admission transaction")?;
    for command in commands {
        v.apply(command).await?;
    }
    let committed = v.node.read(|s| s.hub.as_ref()?.grant.clone()).await;
    require(
        committed.as_ref() == Some(&grant.grant),
        "Hub grant changed during import",
    )
}

const GRANTED: &str = "granted";

fn grant_key(hub: &HubState) -> Option<String> {
    let grant = hub.grant.as_ref()?;
    Some(format!("{}:{}", grant.generation, grant.operation))
}

/// Remembers, before the first write under a pending grant, where the logs of the bots here ended.
/// The caller holds the admission lock.
pub(super) async fn mark_granted(host: &Host, hub: &HubState) -> Outcome<()> {
    let Some(key) = grant_key(hub) else {
        return Ok(());
    };
    let h = host.clone();
    let roster = hub.roster.clone();
    spool(host, move |db| {
        if db.meta(GRANTED, &key)?.is_none() {
            let ends = encode(&rank::ends(&h, &roster))?;
            db.replace(GRANTED, &key, &ends, b"v1")?;
        }
        Ok(())
    })
    .await
}

/// How active this Hub's own bots are, for the copy a joining computer compares its bots with. The
/// grant committed after that computer closed its bots, so what a person did here since is newer.
pub(in crate::bot::auto_hub) async fn incumbent_rank(
    host: &Host,
    hub: &HubState,
) -> Outcome<rank::Rank> {
    let granted = match grant_key(hub) {
        Some(key) => spool(host, move |db| db.meta(GRANTED, &key)).await?,
        None => None,
    };
    let granted = granted
        .map(|ends| serde_json::from_slice(&ends))
        .transpose()
        .map_err(|_| "corrupt Hub grant record")?;
    rank::activity_since(host, hub.roster.clone(), granted).await
}

pub(super) async fn verified(
    host: &Host,
    operation: &str,
    grant: &HubGrant,
) -> Outcome<(Seal, Vec<u8>)> {
    let (s, inventory, body) = sealed(host, operation).await?;
    let op = operation.to_owned();
    let (_, verified) = spool(host, move |db| db.load("verified", &op)).await?;
    require(
        &s.grant(inventory)?.grant == grant && verified == encode(grant)?,
        "unverified Hub grant",
    )?;
    Ok((s, body))
}
