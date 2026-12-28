//! One copy on disk for a picture a thread keeps more than once.
//!
//! Every attachment keeps its own file name and index entry. When the thread already holds the same
//! bytes (by SHA-256), the new name is a second hard link to that file, so removing one name never
//! touches the others. A file system without hard links keeps a full copy, as before.

use std::io::Read;

use sha2::Digest;

use super::*;

/// Makes the new name `name` a link to a file of this thread that holds these bytes. False when
/// there is none, and then nothing was made. Call it only under the thread's write gate and index
/// lock, like [write_new_blob].
fn link_kept(
    thread_dir: &Path,
    index: &Index,
    except: Option<&str>,
    name: &str,
    (size, digest): (u64, &str),
) -> bool {
    let blobs = thread_dir.join("blobs");
    if !std::fs::symlink_metadata(&blobs).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let to = blobs.join(name);
    let kept = index.attachments.values().filter(|entry| {
        entry.sha256 == digest && entry.blob.size_bytes == size && entry.mime.starts_with("image/")
    });
    for entry in kept {
        let Some(from) = entry.blob.path.strip_prefix("blobs/") else {
            continue;
        };
        if !valid_blob_name(from) || except == Some(from) {
            continue;
        }
        let from = blobs.join(from);
        let is_whole = |m: std::fs::Metadata| m.is_file() && m.len() == size;
        if !std::fs::symlink_metadata(&from).is_ok_and(is_whole) {
            continue;
        }
        match std::fs::hard_link(&from, &to) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return false,
            Err(_) => continue,
        }
        // The linked file itself is read: what the index says about it may be out of date.
        if holds(&blobs, name, size, digest) {
            tighten_existing_file(&to);
            return true;
        }
        let _ = std::fs::remove_file(&to);
    }
    false
}

fn holds(blobs: &Path, name: &str, size: u64, digest: &str) -> bool {
    let Ok(file) = open_blob_no_follow(blobs, name) else {
        return false;
    };
    let mut hasher = sha2::Sha256::new();
    let read = std::io::copy(&mut file.take(size.saturating_add(1)), &mut hasher);
    let found: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    read.is_ok_and(|read| read == size) && found == digest
}

/// [write_new_blob], or a link to the same picture this thread already keeps.
pub(super) fn keep_blob(
    thread_dir: &Path,
    index: &Index,
    name: &str,
    mime: &str,
    (bytes, digest): (&[u8], &str),
) -> Result<BlobRef, AssetError> {
    let size_bytes = bytes.len() as u64;
    if mime.starts_with("image/") && link_kept(thread_dir, index, None, name, (size_bytes, digest))
    {
        return Ok(BlobRef {
            path: format!("blobs/{name}"),
            size_bytes,
        });
    }
    write_new_blob(thread_dir, name, bytes)
}

/// Replaces an uploaded picture's file, already in the thread's blobs, with a link to the same
/// picture kept earlier. Best effort: the uploaded file stays when that is not possible.
pub(super) fn share_uploaded(thread_dir: &Path, index: &Index, blob: &BlobRef, digest: &str) {
    let Some(name) = blob.path.strip_prefix("blobs/") else {
        return;
    };
    // The upload sweep removes a file of this name that a crash left behind.
    let tmp = format!("{}{:016x}.tmp", uploads::COPY_PREFIX, rand::random::<u64>());
    if valid_blob_name(name)
        && link_kept(
            thread_dir,
            index,
            Some(name),
            &tmp,
            (blob.size_bytes, digest),
        )
    {
        let blobs = thread_dir.join("blobs");
        let _ = std::fs::rename(blobs.join(&tmp), blobs.join(name));
        // Still there when both names were the same file already.
        let _ = std::fs::remove_file(blobs.join(&tmp));
    }
}
