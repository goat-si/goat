//! Thread boards in a Hub move (Board W2 C05, P0-04). The boards owned by the moved conversations
//! travel as their journals (`board.jsonl`, the authoritative record: events, memberships with
//! `joinedAtSeq` and `membershipGeneration`, parked waiters, delivery receipts, plan revisions and the
//! effective wake policy in its header), with the push wakes still waiting in this machine's outbox
//! and the wake receipts of the moved threads. The journal names uploads by handle, so their
//! bytes and the metadata needed to resolve them travel separately. Free text is redacted. Only
//! moved thread identities change when the destination renames the conversations. Snapshots
//! are derived, so the destination rebuilds them from the journal on first open.

use super::*;
use goat2_contracts::{
    BOARD_ATTACHMENTS_MAX, BOARD_ATTACHMENTS_MAX_TOTAL_BYTES, BlobRef, BoardId,
    attachment_upload::AttachmentUploadRequest,
};
use goat2_host_peer::board_wake::{
    BoardWakeOutbox, BoardWakeReceipts, OutboxEntry, WakeReceipt, rethread_wake_id,
};
use serde_json::{Value, json};

const VERSION: u32 = 1;
/// The fields of a journal line that hold a person's or an agent's words.
const FREE_TEXT: [&str; 4] = ["text", "title", "line", "topic"];

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Boards {
    v: u32,
    /// By owner thread, as named on the source.
    boards: BTreeMap<ThreadId, Board>,
    /// One copy per digest across all boards. Chat history has its own reference walk.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    blobs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outbox: Vec<OutboxEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    receipts: Vec<(String, WakeReceipt)>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Board {
    /// SHA-256 of the journal lines below, one per line, each followed by a newline.
    sha256: String,
    lines: Vec<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    attachments: BTreeMap<String, Attachment>,
}

/// Only the finished upload's public metadata travels. Never carry a PUT token, caller or retry key.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Attachment {
    request: AttachmentUploadRequest,
    sha256: String,
    extension: String,
}

impl Attachment {
    fn size(&self) -> u64 {
        match &self.request {
            AttachmentUploadRequest::File { size_bytes, .. }
            | AttachmentUploadRequest::Image { size_bytes, .. } => *size_bytes,
        }
    }
}

// Walk the committed event records only. Check the per-post limits even for reused handles.
fn visit_attachments(lines: &[Value], mut size: impl FnMut(&str) -> ResultOf<u64>) -> ResultOf<()> {
    for line in lines {
        let Some(ids) = line.get("event").and_then(|e| e.get("attachmentIds")) else {
            continue;
        };
        let ids = ids.as_array().ok_or("invalid Hub board attachment list")?;
        if ids.len() > BOARD_ATTACHMENTS_MAX || line["kind"] != "event" {
            return Err("invalid Hub board attachment count".into());
        }
        let mut seen = BTreeSet::new();
        let mut remaining = BOARD_ATTACHMENTS_MAX_TOTAL_BYTES;
        for id in ids {
            let id = id.as_str().ok_or("invalid Hub board attachment")?;
            if !id.strip_prefix("att_").is_some_and(|s| {
                !s.is_empty()
                    && s.len() <= 96
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            }) || !seen.insert(id)
            {
                return Err("invalid Hub board attachment handle".into());
            }
            remaining = remaining
                .checked_sub(size(id)?)
                .ok_or("Hub board post exceeds budget")?;
        }
    }
    Ok(())
}

fn valid_extension(ext: &str) -> bool {
    (1..=10).contains(&ext.len())
        && ext != "part"
        && ext
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// On Unix use the same held-folder walk as Board admission, including a nonblocking open
/// in case an upload was replaced with a FIFO. Elsewhere use the archive's link checks.
fn read_upload(root: &Path, path: &Path, limit: usize) -> ResultOf<Vec<u8>> {
    let relative = path.strip_prefix(root).map_err(|_| "outside Hub root")?;
    #[cfg(unix)]
    {
        use goat2_host_core::files::anchored::{hold_root, open_file_in};
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;
        let file = hold_root(root)
            .and_then(|(_, fd)| open_file_in(&fd, relative))
            .map_err(|_| "missing or unsafe Hub board upload")?;
        let meta = file
            .metadata()
            .map_err(|_| "cannot inspect Hub board upload")?;
        if !meta.is_file() || meta.nlink() != 1 || meta.len() > limit as u64 {
            return Err("invalid Hub board upload file".into());
        }
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read Hub board upload")?;
        if bytes.len() > limit {
            return Err("excessive Hub board upload".into());
        }
        Ok(bytes)
    }
    #[cfg(not(unix))]
    {
        directory(
            root,
            &root.join(relative.parent().ok_or("missing upload parent")?),
            false,
        )?;
        read(path, limit)?.ok_or_else(|| "missing Hub board upload".into())
    }
}

fn capture_attachments(
    host: &Host,
    owner: &ThreadId,
    lines: &[Value],
    blobs: &mut BTreeMap<String, String>,
    remaining: &mut u64,
) -> ResultOf<BTreeMap<String, Attachment>> {
    let root = &host.options().data_dir;
    let dir = host.board().threads_root().join(owner.as_str());
    let mut attachments = BTreeMap::<String, Attachment>::new();
    // Read the owner's record at most once, even for a long journal of repeated uploads.
    let mut index = None;
    visit_attachments(lines, |id| {
        if let Some(saved) = attachments.get(id) {
            return Ok(saved.size());
        }
        if index.is_none() {
            let bytes = read_upload(root, &dir.join("uploads/uploads.json"), MAX_BLOB)?;
            let record: Value =
                serde_json::from_slice(&bytes).map_err(|_| "invalid Hub board uploads")?;
            if record["v"] != 1 {
                return Err("unsupported Hub board uploads".into());
            }
            index = Some(record);
        }
        let upload = &index.as_ref().ok_or("missing Hub board uploads")?["uploads"][id];
        let reference: BlobRef = serde_json::from_value(upload["blob"].clone())
            .map_err(|_| "missing Hub board upload")?;
        let extension = reference
            .path
            .strip_prefix(&format!("blobs/{id}."))
            .filter(|ext| valid_extension(ext))
            .ok_or("invalid Hub board upload path")?;
        let request: AttachmentUploadRequest = serde_json::from_value(json!({
            "type": upload["type"], "name": upload["name"],
            "mimeType": upload["mimeType"], "sizeBytes": upload["sizeBytes"],
        }))
        .map_err(|_| "invalid Hub board upload metadata")?;
        if upload["sentAt"].as_u64().is_none()
            || !upload["sweptAt"].is_null()
            || !upload["discardedAt"].is_null()
            || reference.size_bytes > BOARD_ATTACHMENTS_MAX_TOTAL_BYTES
            || upload["sizeBytes"].as_u64() != Some(reference.size_bytes)
            || clean(host, &request)? != request
        {
            return Err("invalid or nonportable Hub board upload".into());
        }
        charge(remaining, reference.size_bytes)?;
        let bytes = read_upload(
            root,
            &dir.join(&reference.path),
            reference.size_bytes as usize,
        )?;
        let sha256 = add_blob(host, blobs, &bytes)?;
        if bytes.len() as u64 != reference.size_bytes || upload["sha256"] != sha256 {
            return Err("Hub board upload integrity mismatch".into());
        }
        attachments.insert(
            id.to_owned(),
            Attachment {
                request,
                sha256,
                extension: extension.into(),
            },
        );
        Ok(reference.size_bytes)
    })?;
    Ok(attachments)
}

const EXPANSION_ERROR: &str = "Hub board attachment expansion exceeds budget";

fn charge(remaining: &mut u64, size: u64) -> ResultOf<()> {
    *remaining = size
        .max(1)
        .checked_next_multiple_of(4096)
        .and_then(|allocated| remaining.checked_sub(allocated))
        .ok_or(EXPANSION_ERROR)?;
    Ok(())
}

/// History can spend all of install's MAX_BYTES. Of the separate 4 × manifest + 16 MiB
/// reservation, use one copy of the board hex payload plus 1 MiB for block rounding
/// across the entire move. Count every installed handle, even when its digest is shared.
fn check_expansion(blobs: &BTreeMap<String, String>, remaining: u64) -> ResultOf<()> {
    let encoded: u64 = blobs.values().map(|hex| hex.len() as u64).sum();
    if MAX_BYTES as u64 - remaining > encoded + 1024 * 1024 {
        return Err(EXPANSION_ERROR.into());
    }
    Ok(())
}

fn journal(host: &Host, owner: &ThreadId) -> PathBuf {
    host.board()
        .threads_root()
        .join(owner.as_str())
        .join("board")
        .join("board.jsonl")
}

fn encode(lines: &[Value]) -> ResultOf<Vec<u8>> {
    let mut bytes = Vec::new();
    for line in lines {
        serde_json::to_writer(&mut bytes, line).map_err(|_| "cannot encode Hub board")?;
        bytes.push(b'\n');
    }
    Ok(bytes)
}

fn scrub(host: &Host, value: &mut Value, free: bool) -> ResultOf<()> {
    match value {
        Value::String(s) if free => *s = redact(host, s),
        Value::Array(items) => {
            for item in items {
                scrub(host, item, free)?;
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if redact(host, key) != *key {
                    return Err("secret in Hub board identity".into());
                }
                scrub(host, item, free || FREE_TEXT.contains(&key.as_str()))?;
            }
        }
        _ => (),
    }
    Ok(())
}

/// Only needed when a live probe found an older peer. Avoid exporting the
/// entire history on each retry of an unprotected revision. A board created
/// after admission is covered by the separate check of the sealed export.
pub(in crate::bot::auto_hub) async fn required(host: &Host, roster: &Roster) -> ResultOf<bool> {
    let (host, roster) = (host.clone(), roster.clone());
    tokio::task::spawn_blocking(move || {
        // Imported channels have remapped thread IDs without a platform prefix.
        // Their boards travel on the next move just like those of local channels.
        let mut bots = BTreeMap::new();
        for id in roster.values().map(BotId::new) {
            let routes = channels::references(&host, &id)?
                .into_keys()
                .collect::<BTreeSet<_>>();
            bots.insert(id, routes);
        }
        for card in host.store().cards() {
            let Some((id, routes)) = card.bot_id.as_ref().and_then(|id| bots.get_key_value(id))
            else {
                continue;
            };
            if card.machine.is_some() || card.kind != goat2_contracts::ThreadKind::Bot {
                continue;
            }
            let owned = routes.contains(&card.id)
                || host.bot(id).is_some_and(|bot| bot.owns_chat(&card.id));
            if !owned && !history::channel(&card.id) {
                continue;
            }
            let Some(bytes) = scoped(&host.options().data_dir, &journal(&host, &card.id))? else {
                continue;
            };
            if bytes.is_empty()
                || (!bytes.contains(&b'\n')
                    && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err())
            {
                continue;
            }
            if owned || channels::capture(&host, &card.id)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await
    .map_err(|_| "Hub board lookup interrupted")?
}

/// The boards of `threads` (the moved conversations) and their wake state. None when they have none,
/// so a move without boards keeps the manifest an older Hub reads.
pub(super) fn capture(host: &Host, threads: &BTreeSet<ThreadId>) -> ResultOf<Option<Boards>> {
    let root = &host.options().data_dir;
    let mut boards = BTreeMap::new();
    let mut blobs = BTreeMap::new();
    let mut remaining = MAX_BYTES as u64;
    for owner in threads {
        let Some(bytes) = scoped(root, &journal(host, owner))? else {
            continue;
        };
        // As the journal's own recovery reads it: every newline-terminated record, and a final one
        // without its newline when it is a complete record; an incomplete fragment (an append in
        // flight) is not committed and stays behind.
        let mut lines = Vec::new();
        let mut raws: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
        let tail = raws.pop().filter(|t| !t.is_empty());
        for raw in raws {
            lines.push(serde_json::from_slice(raw).map_err(|_| "corrupt Hub board")?);
        }
        if let Some(record) = tail.and_then(|t| serde_json::from_slice::<Value>(t).ok()) {
            lines.push(record);
        }
        for line in &mut lines {
            scrub(host, line, false)?;
            // The manifest is canonical (sorted keys), so the digest is over the sorted lines.
            line.sort_all_objects();
        }
        if lines.is_empty() {
            continue;
        }
        let sha256 = hash(&encode(&lines)?);
        let attachments = capture_attachments(host, owner, &lines, &mut blobs, &mut remaining)?;
        boards.insert(
            owner.clone(),
            Board {
                sha256,
                lines,
                attachments,
            },
        );
    }
    if boards.is_empty() {
        return Ok(None);
    }
    check_expansion(&blobs, remaining)?;
    let ids: BTreeSet<_> = boards.keys().map(BoardId::for_owner).collect();
    let data = &host.options().data_dir;
    let outbox = BoardWakeOutbox::at(data)
        .export(&ids)
        .map_err(|_| "unreadable board wake outbox")?;
    let receipts = BoardWakeReceipts::at(data)
        .export(threads)
        .map_err(|_| "unreadable board wake receipts")?;
    Ok(Some(Boards {
        v: VERSION,
        boards,
        blobs,
        outbox,
        receipts,
    }))
}

fn renamed(map: &BTreeMap<ThreadId, ThreadId>, s: &str) -> Option<String> {
    let thread = |id: &str| map.get(&ThreadId::new(id)).map(|t| t.as_str().to_owned());
    thread(s)
        .or_else(|| {
            s.strip_prefix(goat2_contracts::BOARD_ID_PREFIX)
                .and_then(thread)
                .map(|t| format!("{}{t}", goat2_contracts::BOARD_ID_PREFIX))
        })
        .or_else(|| {
            s.strip_prefix("thread:")
                .and_then(thread)
                .map(|t| format!("thread:{t}"))
        })
}

/// The journal fields that name a thread or a board (events, memberships, plans, idempotency keys).
const IDENTITY: [&str; 4] = ["boardId", "threadKey", "ownerThreadId", "principalKey"];

/// Renames the moved threads where an identity field names them, and nowhere else (a message whose
/// text happens to be a thread id stays as written).
fn rename(map: &BTreeMap<ThreadId, ThreadId>, value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|v| rename(map, v)),
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                match field {
                    Value::String(s) if IDENTITY.contains(&key.as_str()) => {
                        if let Some(new) = renamed(map, s) {
                            *s = new;
                        }
                    }
                    _ => rename(map, field),
                }
            }
        }
        _ => (),
    }
}

impl Boards {
    /// Checks the snapshot against the move's mapping: every board belongs to a moved conversation,
    /// every journal is whole and matches its digest, and every wake and receipt is one of theirs.
    pub(super) fn validate(&self, map: &Mapping) -> ResultOf<()> {
        if self.v != VERSION || self.boards.is_empty() {
            return Err("unsupported Hub board format".into());
        }
        let mut used = BTreeMap::new();
        let mut remaining = MAX_BYTES as u64;
        for (owner, board) in &self.boards {
            let header = board.lines.first().ok_or("empty Hub board")?;
            if !map.threads.contains_key(owner)
                || header.get("kind").and_then(Value::as_str) != Some("header")
                || board
                    .lines
                    .iter()
                    .any(|l| l.get("v").and_then(Value::as_u64) != Some(1))
                || hash(&encode(&board.lines)?) != board.sha256
            {
                return Err("invalid Hub board".into());
            }
            let mut seen = BTreeSet::new();
            visit_attachments(&board.lines, |id| {
                let a = board
                    .attachments
                    .get(id)
                    .ok_or("missing Hub board attachment")?;
                if seen.insert(id.to_owned()) {
                    charge(&mut remaining, a.size())?;
                    let size = match used.get(&a.sha256) {
                        Some(size) => *size,
                        None => {
                            let size = blob(&self.blobs, &a.sha256)?.len() as u64;
                            used.insert(a.sha256.clone(), size);
                            size
                        }
                    };
                    if size != a.size() || !valid_extension(&a.extension) {
                        return Err("invalid Hub board attachment metadata".into());
                    }
                }
                Ok(a.size())
            })?;
            if seen.len() != board.attachments.len() {
                return Err("unreferenced Hub board attachment".into());
            }
        }
        if used.len() != self.blobs.len() {
            return Err("unreferenced Hub board blob".into());
        }
        check_expansion(&self.blobs, remaining)?;
        let owners: BTreeSet<_> = self.boards.keys().map(BoardId::for_owner).collect();
        if self
            .outbox
            .iter()
            .any(|e| !owners.contains(&e.wake.board_id) || !e.wake.valid())
            || self
                .receipts
                .iter()
                .any(|(_, r)| !map.threads.contains_key(&r.thread_id))
        {
            return Err("unscoped Hub board wake".into());
        }
        Ok(())
    }

    /// Writes the renamed journals (create-only: an identical replay passes, a different board under
    /// the same name refuses), then the wakes and receipts. Runs before the move's `active` receipt.
    pub(super) fn install(&self, host: &Host, map: &Mapping) -> ResultOf<()> {
        self.validate(map)?;
        let root = &host.options().data_dir;
        for (owner, board) in &self.boards {
            let moved = &map.threads[owner];
            if !board.attachments.is_empty() {
                let mut result = Err("missing Hub board thread".into());
                host.store()
                    .with_thread_write_gate(moved, &mut |dir| {
                        result = self.install_attachments(root, dir, board);
                    })
                    .map_err(|_| "cannot install Hub board attachments")?;
                result?;
            }
            let mut lines = board.lines.clone();
            lines.iter_mut().for_each(|l| rename(&map.threads, l));
            let path = journal(host, moved);
            directory(root, path.parent().ok_or("missing board folder")?, true)?;
            publish(&path, &encode(&lines)?)?;
        }
        let moved = |t: &ThreadId| map.threads.get(t).cloned().unwrap_or_else(|| t.clone());
        let outbox = self.outbox.iter().map(|e| {
            let owner = e.wake.board_id.owner_thread_id().map(|t| moved(&t));
            let board = owner.map_or(e.wake.board_id.clone(), |t| BoardId::for_owner(&t));
            OutboxEntry {
                wake: e.wake.moved(board, moved(&e.wake.thread_id)),
                ..e.clone()
            }
        });
        let receipts = self.receipts.iter().filter_map(|(key, r)| {
            let to = moved(&r.thread_id);
            let key = rethread_wake_id(key, &r.thread_id, &to)?;
            Some((
                key,
                WakeReceipt {
                    thread_id: to,
                    ..r.clone()
                },
            ))
        });
        let data = &host.options().data_dir;
        BoardWakeOutbox::at(data)
            .import(outbox.collect())
            .map_err(|_| "cannot keep moved board wakes")?;
        BoardWakeReceipts::at(data)
            .import(receipts.collect())
            .map_err(|_| "cannot keep moved board wake receipts")?;

        // Installation runs under INSTALL, before registration. Wait for that
        // operation to finish before offering local work to the live host.
        let boards: Vec<_> = self
            .boards
            .keys()
            .map(|id| BoardId::for_owner(&map.threads[id]))
            .collect();
        let bots: Vec<_> = map.bots.values().cloned().collect();
        let weak = host.downgrade();
        host.track(&tokio::task::spawn_blocking(move || {
            let Ok(_installed) = INSTALL.lock() else {
                return;
            };
            let Some(host) = weak.upgrade() else { return };
            if bots.iter().all(|id| host.bot(id).is_some()) {
                for board in boards {
                    host.board().effects().schedule_check(&board, 0, true);
                }
            }
        }));
        Ok(())
    }

    /// History has created a new thread. Publish only this board's files, then the two v1
    /// indexes used by asset reads and post admission, before exposing their journal.
    fn install_attachments(&self, root: &Path, dir: &Path, board: &Board) -> ResultOf<()> {
        let files = directory(root, &dir.join("blobs"), true)?;
        let records = directory(root, &dir.join("uploads"), true)?;
        #[cfg(unix)]
        {
            use goat2_host_core::files::anchored::{hold_root, open_dir_in};
            use std::os::unix::fs::PermissionsExt;
            let (_, fd) = hold_root(root).map_err(|_| "cannot open Hub root")?;
            for folder in [&files, &records] {
                let relative = folder.strip_prefix(root).map_err(|_| "outside Hub root")?;
                open_dir_in(&fd, relative)
                    .and_then(|d| {
                        std::fs::File::from(d)
                            .set_permissions(std::fs::Permissions::from_mode(0o700))
                    })
                    .map_err(|_| "cannot protect Hub board attachments")?;
            }
        }
        let mut uploads = BTreeMap::new();
        let mut assets = BTreeMap::new();
        for (id, a) in &board.attachments {
            let bytes = blob(&self.blobs, &a.sha256)?;
            let name = format!("{id}.{}", a.extension);
            publish(&files.join(&name), &bytes)?;
            let reference = BlobRef {
                path: format!("blobs/{name}"),
                size_bytes: a.size(),
            };
            let request =
                serde_json::to_value(&a.request).map_err(|_| "invalid Hub board request")?;
            let mime = goat2_host_core::assets::detect_safe_media_mime(
                request["mimeType"]
                    .as_str()
                    .ok_or("missing Hub board upload type")?,
                request["name"].as_str(),
                Some(&bytes),
            );
            assets.insert(
                id,
                json!({"blob": reference, "mime": mime, "sha256": a.sha256}),
            );
            // A local, already sent upload. No usable URL or source credentials, even on replay.
            uploads.insert(
                id,
                json!({
                    "clientRequestId": format!("hub-board-{id}"), "token": "",
                    "createdAt": 0, "expiresAt": 0, "uploadedAt": 0, "sentAt": 0,
                    "request": request, "name": request["name"], "type": request["type"],
                    "mimeType": request["mimeType"], "sizeBytes": a.size(),
                    "blob": reference, "sha256": a.sha256,
                }),
            );
        }
        publish(
            &dir.join("assets.json"),
            &canonical(&json!({"v": 1, "attachments": assets}))?,
        )?;
        publish(
            &records.join("uploads.json"),
            &canonical(&json!({"v": 1, "uploads": uploads}))?,
        )
    }
}

#[cfg(test)]
#[test]
fn board_expansion_cannot_spend_the_chat_reserve() {
    let map = Mapping {
        threads: BTreeMap::from([
            (ThreadId::new("a"), ThreadId::new("moved_a")),
            (ThreadId::new("b"), ThreadId::new("moved_b")),
        ]),
        bots: BTreeMap::new(),
        roster: BTreeMap::new(),
    };
    let snapshot = |size: usize, handles: usize| {
        let digest = hash(&vec![b'x'; size]);
        let mut lines = vec![json!({"v":1,"kind":"header"})];
        let mut attachments = BTreeMap::new();
        for index in 0..handles {
            let id = format!("att_{index}");
            lines.push(json!({"v":1,"kind":"event","event":{"attachmentIds":[id]}}));
            attachments.insert(id, json!({
                "request":{"type":"file","name":"a.txt","mimeType":"text/plain","sizeBytes":size},
                "extension":"txt","sha256":digest
            }));
        }
        let board = json!({
            "lines":lines, "sha256":hash(&encode(&lines).unwrap()), "attachments":attachments
        });
        serde_json::from_value::<Boards>(json!({
            "v":1, "blobs":{(digest):"78".repeat(size)}, "boards":{"a":board,"b":board}
        }))
        .unwrap()
    };
    // Two boards install 18 files, exactly 128 KiB of hex plus the 1 MiB allowance.
    snapshot(65536, 9).validate(&map).unwrap();
    assert!(snapshot(65536, 10).validate(&map).is_err());
    // 20 MiB of distinct files from a single 64 KiB blob, still below MAX_BYTES.
    let expanded = snapshot(65536, 160);
    assert!(canonical(&expanded).unwrap().len() < 512 * 1024);
    assert_eq!(
        expanded.validate(&map).unwrap_err(),
        "Hub board attachment expansion exceeds budget"
    );
    // The rounding allowance is shared across both boards. Each tiny file costs a block.
    snapshot(1, 128).validate(&map).unwrap();
    assert!(snapshot(1, 129).validate(&map).is_err());
    assert!(snapshot(4097, 65).validate(&map).is_err());
}

#[cfg(test)]
#[test]
fn board_move_requires_exact_upload_coverage_and_charges_reused_bytes_per_post() {
    let owner = ThreadId::new("source");
    let map = Mapping {
        threads: BTreeMap::from([(owner, ThreadId::new("dest"))]),
        bots: BTreeMap::new(),
        roster: BTreeMap::new(),
    };
    let lines = [
        json!({"v":1,"kind":"header"}),
        json!({"v":1,"kind":"event","event":{"attachmentIds":["att_a","att_b"]}}),
        json!({"v":1,"kind":"event","event":{"attachmentIds":["att_a"]}}),
    ];
    let digest = hash(b"x");
    let upload = json!({
        "request":{"type":"file","name":"a.txt","mimeType":"text/plain","sizeBytes":1},
        "extension":"txt","sha256":digest
    });
    let mut wire = json!({"v":1, "blobs":{(digest.clone()): "78"}, "boards":{"source":{
        "lines":lines, "sha256":hash(&encode(&lines).unwrap()),
        "attachments":{"att_a":upload, "att_b":upload}
    }}});
    let validate = |data: &Value| {
        serde_json::from_value::<Boards>(data.clone())
            .unwrap()
            .validate(&map)
    };
    validate(&wire).unwrap();
    assert!(visit_attachments(&lines, |_| Ok(BOARD_ATTACHMENTS_MAX_TOTAL_BYTES)).is_err());
    wire["blobs"][&digest] = json!("79");
    assert!(validate(&wire).is_err());
    wire["blobs"][&digest] = json!("78");
    wire["boards"]["source"]["attachments"]["att_b"]["request"]["sizeBytes"] = json!(2);
    assert!(validate(&wire).is_err());
    wire["boards"]["source"]["attachments"]["att_b"] = upload.clone();
    wire["boards"]["source"]["attachments"]["att_b"]["extension"] = json!("../escape");
    assert!(validate(&wire).is_err());
    wire["boards"]["source"]["attachments"]["att_b"] = upload.clone();
    wire["boards"]["source"]["attachments"]["att_extra"] = upload;
    assert!(validate(&wire).is_err());
    wire["boards"]["source"]["attachments"] = json!({});
    wire["blobs"] = json!({});
    assert!(
        validate(&wire).is_err(),
        "a legacy dangling handle must fail closed"
    );
}

#[cfg(test)]
#[path = "boards_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[tokio::test]
async fn review_wait_live_install_rearms_parked_owner_without_restart() {
    use goat2_contracts::{BoardWaitInput, BoardWaitResult, LogEvent};
    use goat2_host_ports::board::{BoardCaller, BoardStore as _};
    use std::time::Duration;

    let (_src, source) = tests::desk().await;
    let (_dst, dest) = tests::desk().await;
    let (owner, epoch, _) = tests::busy_board(&source).await;
    let store = source.board().store();
    let board_id = BoardId::for_owner(&owner);
    let after_seq = store.summary(&board_id).unwrap().unwrap().high_water;
    // Model an already sealed journal. The source timer cannot race this transfer.
    let wait = BoardWaitInput {
        board_id,
        epoch,
        after_seq,
        filter: Default::default(),
        timeout_ms: Some(50),
        until_answer_to: None,
    };
    let BoardWaitResult::Parked { waiter } = store
        .wait(&BoardCaller::personal_thread(owner), &wait)
        .unwrap()
    else {
        panic!("owner should park");
    };
    let roster = BTreeMap::from([("A/goat".to_owned(), "goat".to_owned())]);
    let bytes = export(&source, &roster).await.unwrap();
    let map = stage(&dest, "wait-move", &bytes).await.unwrap();
    activate(&dest, "wait-move").await.unwrap();
    let moved = dest
        .bot(&BotId::new(&map["A/goat"]))
        .unwrap()
        .session_thread_id;
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tick.tick().await;
            if dest.store().read_after(&moved, 0).unwrap().into_iter().any(|l|
                matches!(l.event, LogEvent::InputAccepted(i) if i.client_request_id.ends_with(waiter.waiter_id.as_str()) && i.text.contains("timed out"))) {
                break;
            }
        }
    }).await.expect("the live destination must wake the moved owner");
    source.shutdown().await;
    dest.shutdown().await;
}
