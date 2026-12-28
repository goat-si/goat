//! Complete, inert Hub snapshots. The coordinator owns the authenticated operation,
//! the freeze/drain barrier and the committed digest. Nothing here starts a turn.
//! As in GOAT 1 channelBotPackages.ts:76-132, export only scoped, portable fields.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use goat2_contracts::{BotId, BotProfile, BotRole, ThreadId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bot::{
    notes,
    proactive::checkpoint::{self, ProactiveClaimLog},
    registry,
};
use crate::core::Host;
use publication::{directory, publish, read};

mod attach;
pub(crate) mod boards;
pub mod channels;
mod history;
mod ledger;
mod publication;
mod routines;
#[cfg(test)]
mod tests;

pub const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_BLOB: usize = goat2_host_ports::bot::hub_files::HUB_MAX_BLOB_BYTES;
const MAX_CHATS: usize = 2048;
type Roster = BTreeMap<String, String>;
type ResultOf<T> = Result<T, String>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    bots: BTreeMap<String, Member>,
    blobs: BTreeMap<String, String>,
    ledger: ledger::Rows,
    routines: Vec<routines::Routine>,
    /// The moved conversations' thread boards (Board W2 C05). Absent when they have none, so the
    /// manifest of a move without boards is the one an older Hub reads; an older Hub refuses a
    /// manifest with boards rather than drop them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    boards: Option<boards::Boards>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    profile: BotProfile,
    avatar: Option<String>,
    notes: Option<String>,
    revision: Option<String>,
    claims: Option<ProactiveClaimLog>,
    chats: Vec<history::Chat>,
    channels: channels::Bindings,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn canonical(value: &impl Serialize) -> ResultOf<Vec<u8>> {
    let mut value = serde_json::to_value(value).map_err(|_| "cannot encode Hub data")?;
    value.sort_all_objects();
    serde_json::to_vec(&value).map_err(|_| "cannot serialize Hub data".into())
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('.')
        && !s.ends_with('.')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}
fn redact(host: &Host, text: &str) -> String {
    goat2_secret_redaction::redact_text(&host.approval_values().redact(text))
}

/// Redact strings inside typed objects before encoding. Abort on secret map keys
/// rather than silently coalescing two independent receipts.
pub(super) fn clean<T: Serialize + serde::de::DeserializeOwned>(
    host: &Host,
    object: &T,
) -> ResultOf<T> {
    fn walk(host: &Host, v: &mut serde_json::Value) -> ResultOf<()> {
        use serde_json::Value;
        match v {
            Value::String(s) => *s = redact(host, s),
            Value::Array(a) => {
                for x in a {
                    walk(host, x)?
                }
            }
            Value::Object(o) => {
                for (key, x) in o {
                    if redact(host, key) != *key {
                        return Err("secret in archive identity".into());
                    }
                    walk(host, x)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    let mut value = serde_json::to_value(object).map_err(|_| "invalid archive object")?;
    walk(host, &mut value)?;
    serde_json::from_value(value).map_err(|_| "unrepresentable archive object".into())
}

/// Bytes may travel only when they fit one blob and redaction would leave them unchanged, read as
/// text: secret-like text inside any file never leaves the machine.
fn portable(host: &Host, data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    data.len() <= MAX_BLOB && redact(host, &text) == text
}
fn hex(data: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(data.len() * 2);
    for byte in data {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 15) as usize] as char);
    }
    encoded
}
fn add_blob(host: &Host, blobs: &mut BTreeMap<String, String>, data: &[u8]) -> ResultOf<String> {
    let key = hash(data);
    if !blobs.contains_key(&key) {
        if !portable(host, data)
            || blobs.values().map(String::len).sum::<usize>() + 2 * data.len() > MAX_BYTES
        {
            return Err("nonportable or excessive attachment".into());
        }
        blobs.insert(key.clone(), hex(data));
    }
    Ok(key)
}
fn blob(blobs: &BTreeMap<String, String>, key: &str) -> ResultOf<Vec<u8>> {
    let hex = blobs.get(key).ok_or("missing Hub blob")?;
    if hex.len() > 2 * MAX_BLOB || !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return Err("invalid Hub blob".into());
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid Hub blob")?;
    if hash(&bytes) != key {
        return Err("Hub blob digest mismatch".into());
    }
    Ok(bytes)
}

fn scoped(root: &Path, path: &Path) -> ResultOf<Option<Vec<u8>>> {
    directory(root, path.parent().ok_or("missing archive parent")?, false)?;
    read(path, MAX_BLOB)
}

/// The cheap part of [capture]: a roster conversation that is mid-turn or waits on a machine-local
/// approval cannot be copied yet. Reads only in-memory state, so a caller can retry it freely and
/// keep its backoff for exports that failed after reading history.
pub(super) fn ready(host: &Host, roster: &Roster) -> ResultOf<()> {
    let cards = host.store().cards();
    for id in roster.values() {
        let bot = host.bot(&BotId::new(id)).ok_or("missing Hub bot")?;
        for thread in conversations(host, &bot, &cards)?.1 {
            if let Some((_, fold)) = host.store().card_and_fold(&thread) {
                history::pending(&fold)?;
            }
        }
    }
    Ok(())
}

/// The conversations a bot's copy carries: its session, its channel threads and its chat tabs.
fn conversations(
    host: &Host,
    bot: &BotProfile,
    cards: &[goat2_contracts::ThreadCard],
) -> ResultOf<(channels::Bindings, Vec<ThreadId>)> {
    let channels = channels::for_export(host, bot, cards)?;
    let mut ids = vec![bot.session_thread_id.clone()];
    ids.extend(channels.keys().cloned());
    ids.extend(bot.chat_tabs.iter().map(|t| t.thread_id.clone()));
    ids.sort();
    Ok((channels, ids))
}

fn capture(host: &Host, roster: &Roster) -> ResultOf<(Vec<u8>, bool)> {
    if roster.is_empty() || roster.len() > 256 {
        return Err("invalid Hub roster".into());
    }
    let root = &host.options().data_dir;
    let mut bots = BTreeMap::new();
    let mut blobs = BTreeMap::new();
    let mut deferred = attach::Deferred::default();
    let mut omitted = 0;
    let mut remaining = MAX_BYTES;
    let cards = host.store().cards();
    let mut threads = BTreeSet::new();
    for (logical, id) in roster {
        if !valid(id) || redact(host, logical) != *logical {
            return Err("invalid Hub bot ID".into());
        }
        let bot = host.bot(&BotId::new(id)).ok_or("missing Hub bot")?;
        let profile_bytes = scoped(root, &root.join("bots").join(format!("{id}.json")))?
            .ok_or("missing Hub profile record")?;
        let persisted: BotProfile =
            serde_json::from_slice(&profile_bytes).map_err(|_| "invalid Hub profile record")?;
        if persisted != bot {
            return Err("Hub profile changed".into());
        }
        let mut profile: BotProfile = clean(host, &bot)?;
        if bot.bot_id != profile.bot_id
            || bot.session_thread_id != profile.session_thread_id
            || bot.chat_tabs != profile.chat_tabs
        {
            return Err("nonportable profile identity".into());
        }
        profile.approved_fallbacks.clear();
        let avatar = if let Some(url) = &profile.face.image_url {
            let file = url
                .strip_prefix("/api/bots/avatars/")
                .filter(|_| goat2_contracts::is_valid_bot_avatar_path(url))
                .ok_or("invalid bot avatar")?;
            let image =
                scoped(root, &root.join("bots/avatars").join(file))?.ok_or("missing bot avatar")?;
            // An avatar that cannot travel leaves the copied profile without one.
            let key = add_blob(host, &mut blobs, &image).ok();
            if key.is_none() {
                profile.face.image_url = None;
                omitted += 1;
            }
            key
        } else {
            None
        };
        let path = notes::canonical_notes_path(root, id);
        let memory = scoped(root, &path)?;
        let legacy = scoped(root, &notes::legacy_notes_path(root, id))?;
        if memory.is_some() && legacy.is_some() && memory != legacy {
            return Err("unmerged legacy bot notes".into());
        }
        let notes = memory
            .or(legacy)
            .map(|bytes| String::from_utf8(bytes).map(|s| redact(host, &s)))
            .transpose()
            .map_err(|_| "invalid bot notes")?;
        let revision = notes.as_deref().map(notes::revision_of);
        let claims = if let Some(bytes) = scoped(root, &checkpoint::claim_file_path(root, id))? {
            let claims: ProactiveClaimLog =
                serde_json::from_slice(&bytes).map_err(|_| "invalid proactive claims")?;
            if claims.version != 1 || claims != clean(host, &claims)? {
                return Err("nonportable claims".into());
            }
            Some(claims)
        } else {
            None
        };
        let (channels, ids) = conversations(host, &bot, &cards)?;
        let mut chats = Vec::new();
        for thread in ids {
            if !threads.insert(thread.clone()) || threads.len() > MAX_CHATS {
                return Err("duplicate or excessive Hub chat".into());
            }
            chats.push(history::capture(
                host,
                &thread,
                &bot.bot_id,
                &mut deferred,
                &mut remaining,
            )?);
        }
        let member = Member {
            profile,
            avatar,
            notes,
            revision,
            claims,
            channels,
            chats,
        };
        remaining = remaining
            .checked_sub(member.notes.as_ref().map_or(0, String::len))
            .and_then(|n| n.checked_sub(canonical(&member.claims).ok()?.len()))
            .and_then(|n| n.checked_sub(canonical(&member.channels).ok()?.len()))
            .ok_or("Hub memory exceeds budget")?;
        bots.insert(logical.clone(), member);
    }
    let mut archive = Manifest {
        version: 1,
        bots,
        blobs,
        ledger: ledger::capture(host, roster, &threads)?,
        routines: routines::capture(host, &threads)?,
        boards: boards::capture(host, &threads)?,
    };
    let room = MAX_BYTES.saturating_sub(canonical(&archive)?.len());
    omitted += attach::attach(host, &mut archive.bots, &mut archive.blobs, deferred, room)?;
    if omitted > 0 {
        tracing::info!(
            omitted,
            "Hub copy leaves out attachments that cannot travel"
        );
    }
    archive.mapping("validation")?;
    let bytes = canonical(&archive)?;
    if bytes.len() > MAX_BYTES {
        return Err("Hub manifest exceeds budget".into());
    }
    Ok((bytes, archive.boards.is_some()))
}

// OUT may have been sealed by an earlier binary. Read the top-level field
// from the immutable body, without decoding or copying the blob strings.
pub(super) fn carries_boards(bytes: &[u8]) -> ResultOf<bool> {
    #[derive(Deserialize)]
    struct Fields {
        boards: Option<serde::de::IgnoredAny>,
    }
    let fields: Fields = serde_json::from_slice(bytes).map_err(|_| "invalid Hub export")?;
    Ok(fields.boards.is_some())
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Mapping {
    roster: Roster,
    bots: BTreeMap<BotId, BotId>,
    threads: BTreeMap<ThreadId, ThreadId>,
}

fn local(prefix: &str, operation: &str, key: &str) -> String {
    let digest = hash(format!("hub-v1/{prefix}/{operation}/{key}").as_bytes());
    format!("{prefix}_{}", &digest[..32])
}

impl Manifest {
    fn mapping(&self, op: &str) -> ResultOf<Mapping> {
        if self.version != 1
            || self.bots.len() > 256
            || self
                .bots
                .values()
                .filter(|b| b.profile.role == BotRole::Main)
                .count()
                != 1
        {
            return Err("invalid Hub inventory".into());
        }
        let mut map = Mapping {
            roster: Roster::new(),
            bots: BTreeMap::new(),
            threads: BTreeMap::new(),
        };
        let mut routes = BTreeSet::new();
        for (logical, member) in &self.bots {
            let p = &member.profile;
            if !logical
                .split_once('/')
                .is_some_and(|(a, b)| valid(a) && valid(b))
                || !valid(p.bot_id.as_str())
                || !p.approved_fallbacks.is_empty()
                || p.chat_tabs.len() > goat2_contracts::BOT_CHAT_TABS_MAX
                || member.notes.as_deref().map(notes::revision_of) != member.revision
                || member.claims.as_ref().is_some_and(|c| c.version != 1)
                || p.face.image_url.is_some() != member.avatar.is_some()
                || p.face
                    .image_url
                    .as_ref()
                    .is_some_and(|s| !goat2_contracts::is_valid_bot_avatar_path(s))
                || !registry::instructions_fit(p.instructions.as_deref())
            {
                return Err("invalid Hub profile".into());
            }
            let id = local("bot", op, logical);
            map.roster.insert(logical.clone(), id.clone());
            if map.bots.insert(p.bot_id.clone(), BotId::new(id)).is_some() {
                return Err("duplicate Hub bot".into());
            }
            let mut expected = BTreeSet::from([p.session_thread_id.clone()]);
            for t in &p.chat_tabs {
                if !expected.insert(t.thread_id.clone()) {
                    return Err("duplicate Hub tab".into());
                }
            }
            channels::validate(&member.channels)?;
            for (id, binding) in &member.channels {
                // Connector resolution requires exactly one destination across the roster.
                if !expected.insert(id.clone())
                    || !routes.insert((&binding.machine, &binding.source_thread))
                {
                    return Err("duplicate channel binding".into());
                }
            }
            for chat in &member.chats {
                if !expected.remove(&chat.id)
                    || !valid(chat.id.as_str())
                    || map
                        .threads
                        .insert(
                            chat.id.clone(),
                            ThreadId::new(local("thr", op, chat.id.as_str())),
                        )
                        .is_some()
                    || map.threads.len() > MAX_CHATS
                {
                    return Err("unscoped Hub conversation".into());
                }
            }
            if !expected.is_empty() {
                return Err("missing Hub conversation".into());
            }
        }
        Ok(map)
    }
}

fn operation_dir(host: &Host, op: &str, create: bool) -> ResultOf<PathBuf> {
    if op.is_empty() || op.len() > 512 {
        return Err("invalid operation".into());
    }
    let root = &host.options().data_dir;
    directory(
        root,
        &root.join("hub-archives").join(hash(op.as_bytes())),
        create,
    )
}

/// The bots of transfers staged here whose activation is not recorded as finished. A crash can
/// leave such a bot's profile and ledger rows on disk before the receipt.
pub(crate) fn unfinished_bots(host: &Host) -> BTreeSet<BotId> {
    let Ok(operations) = std::fs::read_dir(host.options().data_dir.join("hub-archives")) else {
        return BTreeSet::new();
    };
    operations
        .flatten()
        .map(|dir| dir.path())
        .filter(|dir| !matches!(read(&dir.join("active"), MAX_BYTES), Ok(Some(_))))
        .filter_map(|dir| read(&dir.join("mapping"), MAX_BYTES).ok().flatten())
        .filter_map(|bytes| serde_json::from_slice::<(String, Mapping)>(&bytes).ok())
        .flat_map(|(_, map)| map.bots.into_values())
        .collect()
}

pub(super) fn portable_webhooks(
    host: &Host,
    gateway: &goat2_host_core::gateway::store::GatewayStore,
) -> ResultOf<Vec<(String, ThreadId)>> {
    routines::portable_webhooks(host, gateway)
}

/// The chats an activated operation installed, by the ids they had in its archive.
pub(super) fn installed_chats(
    host: &Host,
    operation: &str,
) -> ResultOf<BTreeMap<ThreadId, ThreadId>> {
    let dir = operation_dir(host, operation, false)?;
    let active = read(&dir.join("active"), MAX_BYTES)?.ok_or("Hub not installed here")?;
    let (_, map): (String, Mapping) =
        serde_json::from_slice(&active).map_err(|_| "invalid activation receipt")?;
    Ok(map.threads)
}

fn decode(bytes: &[u8]) -> ResultOf<Manifest> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err("invalid Hub manifest size".into());
    }
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| "malformed Hub manifest")?;
    if canonical(&manifest)? != bytes {
        return Err("noncanonical Hub manifest".into());
    }
    Ok(manifest)
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Verify,
    Candidate,
    Stage,
    Activate,
}

fn install(host: &Host, op: &str, bytes: &[u8], action: Operation) -> ResultOf<Roster> {
    let activate = action == Operation::Activate;
    let manifest = decode(bytes)?;
    // The first seal of an archive edit can legitimately contain an archived
    // member until the roster CAS. It is durable data but cannot become Home.
    if action != Operation::Verify
        && manifest
            .bots
            .values()
            .any(|m| m.profile.archived_at.is_some())
    {
        return Err("Hub roster edit needs recovery before installation".into());
    }
    let key = hash(op.as_bytes());
    let map = manifest.mapping(&key)?;
    let dir = operation_dir(host, op, action == Operation::Stage)?;
    let receipt = canonical(&(hash(bytes), &map))?;
    let ready = read(&dir.join("ready"), MAX_BYTES)?;
    if ready.as_ref().is_some_and(|r| r != &receipt) || (activate && ready.is_none()) {
        return Err("missing or conflicting Hub receipt".into());
    }
    let root = &host.options().data_dir;
    if let Some(done) = read(&dir.join("active"), MAX_BYTES)? {
        if done != receipt
            || ready.is_none()
            || read(&dir.join("mapping"), MAX_BYTES)?.as_ref() != Some(&receipt)
            || read(&dir.join("manifest"), MAX_BYTES)?.as_deref() != Some(bytes)
            || map.bots.values().any(|id| host.bot(id).is_none())
            || map
                .threads
                .values()
                .any(|id| host.store().card(id).is_none())
        {
            return Err("invalid activation receipt".into());
        }
        return Ok(map.roster);
    }
    let (free, _) = goat2_fleet::probe::read_disk(root).ok_or("unknown Hub storage capacity")?;
    if free
        < bytes.len() as u64 * 4
            + map.threads.len() as u64 * 65536
            + MAX_BYTES as u64
            + 16 * 1024 * 1024
    {
        return Err("insufficient Hub storage".into());
    }
    if action == Operation::Stage {
        publish(&dir.join("manifest"), bytes)?;
        publish(&dir.join("mapping"), &receipt)?;
    } else if activate && read(&dir.join("mapping"), MAX_BYTES)?.as_ref() != Some(&receipt) {
        return Err("missing Hub mapping".into());
    }
    let mut profiles = Vec::new();
    let mut used = BTreeSet::new();
    let mut avatars = BTreeMap::new();
    for member in manifest.bots.values() {
        let mut p = member.profile.clone();
        p.bot_id = map.bots[&p.bot_id].clone();
        p.session_thread_id = map.threads[&p.session_thread_id].clone();
        for t in &mut p.chat_tabs {
            t.thread_id = map.threads[&t.thread_id].clone();
        }
        if let Some(avatar) = &member.avatar {
            let image = if used.insert(avatar.clone()) {
                Some(blob(&manifest.blobs, avatar)?)
            } else {
                None
            };
            let ext = p
                .face
                .image_url
                .as_deref()
                .and_then(|s| s.rsplit_once('.'))
                .ok_or("bad avatar")?
                .1;
            let name = format!("av_{}.{}", &avatar[..32], ext);
            if avatars
                .insert(avatar.clone(), name.clone())
                .is_some_and(|n| n != name)
            {
                return Err("conflicting avatar format".into());
            }
            if activate && let Some(image) = image {
                let folder = directory(root, &root.join("bots/avatars"), true)?;
                publish(&folder.join(&name), &image)?;
            }
            p.face.image_url = Some(format!("/api/bots/avatars/{name}"));
        }
        profiles.push(p);
    }
    routines::validate(&manifest.routines, &map)?;
    ledger::validate(&manifest.ledger, &map)?;
    if let Some(boards) = &manifest.boards {
        boards.validate(&map)?;
    }
    history::build(host, &manifest, &map, &mut used, activate, &receipt)?;
    if used.len() != manifest.blobs.len() {
        return Err("unreferenced archive blobs".into());
    }
    if activate {
        // Boards first: the conversations they belong to exist now, and nothing is active yet.
        if let Some(boards) = &manifest.boards {
            boards.install(host, &map)?;
        }
        let bots = directory(root, &root.join("bots"), true)?;
        for (m, p) in manifest.bots.values().zip(&profiles) {
            let id = p.bot_id.as_str();
            channels::install(host, &p.bot_id, &m.channels, &map)?;
            if let Some(text) = &m.notes {
                let path = notes::canonical_notes_path(root, id);
                directory(root, path.parent().ok_or("missing memory parent")?, true)?;
                publish(&path, text.as_bytes())?;
            }
            if let Some(claims) = &m.claims {
                let path = checkpoint::claim_file_path(root, id);
                directory(root, path.parent().ok_or("missing claims parent")?, true)?;
                publish(&path, &canonical(claims)?)?;
            }
            publish(&bots.join(format!("{id}.json")), &canonical(p)?)?;
        }
        ledger::install(host, &manifest.ledger, &map)?;
        routines::install(host, &manifest.routines, &map, &key)?;
        // Thread ids are scoped to the computer that made them: only a verified
        // installation of this computer's own seal may rebind its local routines.
        if read(&dir.join("own"), MAX_BYTES)?.as_ref() == Some(&receipt) {
            routines::rebind_local(host, &map)?;
        }
        registry::register_hub_profiles(host, &profiles)?;
        publish(&dir.join("active"), &receipt)?;
    } else if action == Operation::Stage {
        publish(&dir.join("ready"), &receipt)?;
    }
    Ok(map.roster)
}

#[cfg(test)]
async fn export(host: &Host, roster: &Roster) -> ResultOf<Vec<u8>> {
    export_with_boards(host, roster).await.map(|(body, _)| body)
}

pub(super) async fn export_with_boards(host: &Host, roster: &Roster) -> ResultOf<(Vec<u8>, bool)> {
    let (host, roster) = (host.clone(), roster.clone());
    tokio::task::spawn_blocking(move || capture(&host, &roster))
        .await
        .map_err(|_| "Hub export interrupted")?
}

/// A late solo contributes its own control state. Keep its receipt and
/// watermark references in the same namespace as the committed inventory.
pub(super) async fn export_solo(
    host: &Host,
    roster: &Roster,
    inventory: &goat2_control::state::HubInventory,
) -> ResultOf<Vec<u8>> {
    let (host, roster, inventory) = (host.clone(), roster.clone(), inventory.clone());
    tokio::task::spawn_blocking(move || {
        let mut manifest = decode(&capture(&host, &roster)?.0)?;
        manifest.ledger.remap(&inventory);
        for task in &mut manifest.routines {
            if let Some(id) = inventory.schedule_reference(&task.id) {
                task.id = id;
            }
        }
        canonical(&manifest)
    })
    .await
    .map_err(|_| "Hub inventory export interrupted")?
}

static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub async fn stage(
    host: &Host,
    operation: &str,
    bytes: &[u8],
) -> Result<BTreeMap<String, String>, String> {
    validate(host, operation, bytes, Operation::Stage).await
}

/// Stage this computer's own verified seal (late-solo adoption). Its activation also
/// rebinds the local-only routines of the reinstalled chats (#6215), so the marker is
/// durable and bound to this exact staged receipt.
pub(super) async fn stage_own(host: &Host, operation: &str, bytes: &[u8]) -> ResultOf<Roster> {
    let roster = stage(host, operation, bytes).await?;
    let (host, op) = (host.clone(), operation.to_owned());
    tokio::task::spawn_blocking(move || {
        let _guard = INSTALL.lock().map_err(|_| "Hub install interrupted")?;
        let dir = operation_dir(&host, &op, false)?;
        let ready = read(&dir.join("ready"), MAX_BYTES)?.ok_or("missing Hub receipt")?;
        if read(&dir.join("own"), MAX_BYTES)?.as_ref() != Some(&ready) {
            publish(&dir.join("own"), &ready)?;
        }
        Ok::<_, String>(())
    })
    .await
    .map_err(|_| "Hub staging interrupted")??;
    Ok(roster)
}

/// The durable replica already lives in the bounded transfer store. Only an actual
/// installation needs a second persistent copy and a recovery receipt.
pub(super) async fn verify_replica(host: &Host, operation: &str, bytes: &[u8]) -> ResultOf<Roster> {
    #[cfg(test)]
    use crate::bot::HostBots as _;
    #[cfg(test)]
    if host
        .bot_services()
        .auto_hub
        .refuse_copies
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Err("Hub replica store unavailable".into());
    }
    #[cfg(test)]
    if host
        .bot_services()
        .auto_hub
        .legacy_archive
        .load(std::sync::atomic::Ordering::Relaxed)
        && serde_json::from_slice::<serde_json::Value>(bytes)
            .unwrap()
            .get("boards")
            .is_some()
    {
        return Err("malformed Hub manifest".into());
    }
    validate(host, operation, bytes, Operation::Verify).await
}

pub(super) async fn verify_candidate(
    host: &Host,
    operation: &str,
    bytes: &[u8],
) -> ResultOf<Roster> {
    validate(host, operation, bytes, Operation::Candidate).await
}

async fn validate(
    host: &Host,
    operation: &str,
    bytes: &[u8],
    action: Operation,
) -> ResultOf<Roster> {
    if bytes.len() > MAX_BYTES {
        return Err("Hub manifest exceeds budget".into());
    }
    let (host, op, bytes) = (host.clone(), operation.to_owned(), bytes.to_vec());
    tokio::task::spawn_blocking(move || {
        let _guard = INSTALL.lock().map_err(|_| "Hub install interrupted")?;
        install(&host, &op, &bytes, action)
    })
    .await
    .map_err(|_| "Hub staging interrupted")?
}

pub async fn activate(host: &Host, operation: &str) -> Result<(), String> {
    let (host, op) = (host.clone(), operation.to_owned());
    tokio::task::spawn_blocking(move || {
        let _guard = INSTALL.lock().map_err(|_| "Hub install interrupted")?;
        let dir = operation_dir(&host, &op, false)?;
        let bytes = read(&dir.join("manifest"), MAX_BYTES)?.ok_or("missing Hub manifest")?;
        install(&host, &op, &bytes, Operation::Activate).map(drop)
    })
    .await
    .map_err(|_| "Hub activation interrupted")?
}
