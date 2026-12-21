//! Chat attachments join a Hub copy last, after every other part of it is built, so they can only
//! use the room the rest leaves under [MAX_BYTES]. Each conversation is walked newest first. An
//! attachment that cannot travel (secret-like bytes, over [MAX_BLOB], a length that does not match
//! its record, a missing blob file, or no room left) is left out of its message, and the message
//! still travels. One such attachment used to fail the whole copy, which kept the Hub dirty and
//! re-read every attachment on each retry (devlog 2026-12-21-host-cpu-autohub-livelock). Other
//! store errors still fail the copy: they can clear on their own and the export backs off.
use super::*;
use goat2_contracts::BlobRef;

const PLACEHOLDER: &str = "hub-pending-";
/// What one placed reference adds to the manifest besides a new blob's hex body: the 64-character
/// key in its path (the placeholder it replaces is shorter).
const REFERENCE: usize = 64;
/// What a new blob entry adds besides its hex body: its 64-character key and JSON punctuation.
const ENTRY: usize = 64 + 8;

/// The original blob references of the attachments history capture saw, in order, with whether
/// the attachment record's size matched its blob reference.
#[derive(Default)]
pub(super) struct Deferred(Vec<(ThreadId, BlobRef, bool)>);

impl Deferred {
    /// Remember where the bytes are and leave a placeholder that [attach] replaces or removes.
    pub(super) fn defer(&mut self, thread: &ThreadId, reference: &mut BlobRef, size: u64) {
        let placeholder = format!("{PLACEHOLDER}{}", self.0.len());
        let path = std::mem::replace(&mut reference.path, placeholder);
        self.0.push((
            thread.clone(),
            BlobRef {
                path,
                size_bytes: reference.size_bytes,
            },
            size == reference.size_bytes,
        ));
    }
}

/// Replace every placeholder with its blob key, or remove the attachment. Returns how many
/// attachment references were left out.
pub(super) fn attach(
    host: &Host,
    bots: &mut BTreeMap<String, Member>,
    blobs: &mut BTreeMap<String, String>,
    deferred: Deferred,
    mut room: usize,
) -> ResultOf<usize> {
    let mut decided = BTreeMap::<(ThreadId, String), Option<String>>::new();
    let mut omitted = 0;
    for chat in bots.values_mut().flat_map(|member| &mut member.chats) {
        for line in chat.lines.iter_mut().rev() {
            let Some(list) = history::attachment_list(&mut line.event) else {
                continue;
            };
            let mut kept = Vec::with_capacity(list.len());
            for mut attachment in std::mem::take(list) {
                let reference = attachment.blob.as_mut().ok_or("attachment bytes missing")?;
                let (thread, original, sized) = reference
                    .path
                    .strip_prefix(PLACEHOLDER)
                    .and_then(|index| index.parse::<usize>().ok())
                    .and_then(|index| deferred.0.get(index))
                    .ok_or("unresolved Hub attachment")?;
                let source = (thread.clone(), original.path.clone());
                let key = match decided.get(&source) {
                    Some(key) => key.clone(),
                    None if !sized => None,
                    None => {
                        let key = place(host, blobs, thread, original, &mut room)?;
                        decided.insert(source, key.clone());
                        key
                    }
                };
                match key {
                    Some(key) if room >= REFERENCE => {
                        room -= REFERENCE;
                        reference.path = key;
                        kept.push(attachment);
                    }
                    _ => omitted += 1,
                }
            }
            *list = kept;
        }
    }
    Ok(omitted)
}

/// The blob key of an attachment that can travel and fits, or `None` to leave it out. A new blob
/// leaves room for its first reference, so no placed blob ends up unreferenced.
fn place(
    host: &Host,
    blobs: &mut BTreeMap<String, String>,
    thread: &ThreadId,
    reference: &BlobRef,
    room: &mut usize,
) -> ResultOf<Option<String>> {
    if reference.size_bytes > MAX_BLOB as u64 {
        return Ok(None);
    }
    let data = match host.store().read_blob_bounded(thread, reference, MAX_BLOB) {
        Ok(data) => data,
        Err(
            goat2_thread_store::StoreError::PayloadTooLarge(_)
            | goat2_thread_store::StoreError::InvalidBlobPath(_),
        ) => return Ok(None),
        Err(goat2_thread_store::StoreError::Io(error))
            if error.kind() == std::io::ErrorKind::NotFound =>
        {
            return Ok(None);
        }
        Err(_) => return Err("invalid or missing Hub blob".into()),
    };
    if data.len() as u64 != reference.size_bytes {
        return Ok(None);
    }
    let key = hash(&data);
    if blobs.contains_key(&key) {
        return Ok(Some(key));
    }
    let cost = 2 * data.len() + ENTRY + REFERENCE;
    if cost > *room || !portable(host, &data) {
        return Ok(None);
    }
    *room -= cost - REFERENCE;
    blobs.insert(key.clone(), hex(&data));
    Ok(Some(key))
}

#[cfg(test)]
#[path = "attach_tests.rs"]
mod tests;
