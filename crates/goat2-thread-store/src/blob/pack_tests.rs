//! The cold blob pack format and the read fallback (RED before `pack.rs`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::pack::{self, PACK_FILE, Pack};
use super::*;

fn blobs(n: usize, size: usize) -> BTreeMap<String, Vec<u8>> {
    (0..n)
        .map(|i| {
            let text: String = (0..size)
                .map(|j| char::from(b'a' + ((i * 7 + j * 13) % 26) as u8))
                .collect();
            (format!("item-{i}-0123abcd.txt"), text.into_bytes())
        })
        .collect()
}

fn thread_with_pack(dir: &Path, content: &BTreeMap<String, Vec<u8>>) {
    let blobs_dir = dir.join(BLOB_DIR);
    fs::create_dir_all(&blobs_dir).unwrap();
    pack::write_pack(&blobs_dir, content, false).unwrap();
}

#[test]
fn a_pack_round_trips_every_blob_across_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let mut content = blobs(300, 3000);
    // One blob larger than a chunk gets a chunk of its own; an empty blob is kept too.
    content.insert(
        "big-00000000.txt".into(),
        vec![b'z'; pack::CHUNK_TARGET * 2 + 5],
    );
    content.insert("empty-00000000.txt".into(), Vec::new());
    thread_with_pack(dir.path(), &content);
    let mut opened = Pack::open(dir.path()).unwrap().expect("pack");
    assert_eq!(opened.entry_count(), content.len());
    for (name, bytes) in &content {
        assert_eq!(
            opened.read(name).unwrap().as_deref(),
            Some(bytes.as_slice())
        );
        assert_eq!(
            read_blob(dir.path(), &format!("blobs/{name}")).unwrap(),
            *bytes
        );
    }
    assert_eq!(opened.read_all().unwrap(), content);
    assert_eq!(opened.read("absent-00000000.txt").unwrap(), None);
}

#[test]
fn a_loose_file_wins_and_a_missing_one_falls_back_to_the_pack() {
    let dir = tempfile::tempdir().unwrap();
    let content = blobs(3, 100);
    thread_with_pack(dir.path(), &content);
    let name = content.keys().next().unwrap().clone();
    // Loose and packed (a crash before the unlink): the same bytes either way.
    fs::write(dir.path().join(BLOB_DIR).join(&name), &content[&name]).unwrap();
    let path = format!("blobs/{name}");
    assert_eq!(read_blob(dir.path(), &path).unwrap(), content[&name]);
    fs::remove_file(dir.path().join(BLOB_DIR).join(&name)).unwrap();
    assert_eq!(read_blob(dir.path(), &path).unwrap(), content[&name]);
    let blob = BlobRef {
        path: path.clone(),
        size_bytes: 100,
    };
    assert_eq!(
        read_blob_bounded(dir.path(), &blob, 100).unwrap(),
        content[&name]
    );
    assert!(matches!(
        read_blob_bounded(dir.path(), &blob, 99),
        Err(StoreError::PayloadTooLarge(_))
    ));
    let wrong = BlobRef {
        path,
        size_bytes: 7,
    };
    assert!(matches!(
        read_blob_bounded(dir.path(), &wrong, 100),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData
    ));
    // Neither loose nor packed: the loose file's not-found error, as before packs existed.
    assert!(matches!(
        read_blob(dir.path(), "blobs/absent-00000000.txt"),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound
    ));
}

#[test]
fn the_pack_itself_is_not_a_blob_and_partials_are_swept() {
    let dir = tempfile::tempdir().unwrap();
    thread_with_pack(dir.path(), &blobs(2, 10));
    assert!(matches!(
        read_blob(dir.path(), &format!("blobs/{PACK_FILE}")),
        Err(StoreError::InvalidBlobPath(_))
    ));
    let partial = dir.path().join(BLOB_DIR).join(".pack-v1.deadbeef.partial");
    fs::write(&partial, b"torn").unwrap();
    assert_eq!(
        pack::remove_partials(&dir.path().join(BLOB_DIR)).unwrap(),
        1
    );
    assert!(!partial.exists());
    assert!(dir.path().join(BLOB_DIR).join(PACK_FILE).exists());
}

/// Every damage a pack can carry fails closed: an error, never other bytes.
#[test]
fn a_damaged_pack_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let content = blobs(50, 2000);
    thread_with_pack(dir.path(), &content);
    let path = dir.path().join(BLOB_DIR).join(PACK_FILE);
    let good = fs::read(&path).unwrap();
    let name = content.keys().next().unwrap().clone();
    let blob_path = format!("blobs/{name}");
    let damaged_reads = |bytes: Vec<u8>| {
        fs::write(&path, bytes).unwrap();
        match read_blob(dir.path(), &blob_path) {
            Err(StoreError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{e}"),
            other => panic!("expected damage, got {other:?}"),
        }
    };
    // A flipped byte inside the first chunk's frame.
    let mut flipped = good.clone();
    flipped[40] ^= 0xff;
    damaged_reads(flipped);
    // Cut short.
    damaged_reads(good[..good.len() - 30].to_vec());
    // A footer pointing outside the file.
    let mut far = good.clone();
    let at = far.len() - 24;
    far[at..at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    damaged_reads(far);
    // A bad header.
    let mut header = good.clone();
    header[0] = b'X';
    damaged_reads(header);
    // An empty file.
    damaged_reads(Vec::new());
    fs::write(&path, &good).unwrap();
    assert_eq!(read_blob(dir.path(), &blob_path).unwrap(), content[&name]);
}

#[cfg(unix)]
#[test]
fn links_are_never_followed_to_or_through_a_pack() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let content = blobs(2, 10);
    thread_with_pack(elsewhere.path(), &content);
    let name = content.keys().next().unwrap().clone();
    fs::create_dir_all(dir.path().join(BLOB_DIR)).unwrap();
    std::os::unix::fs::symlink(
        elsewhere.path().join(BLOB_DIR).join(PACK_FILE),
        dir.path().join(BLOB_DIR).join(PACK_FILE),
    )
    .unwrap();
    assert!(matches!(
        read_blob(dir.path(), &format!("blobs/{name}")),
        Err(StoreError::InvalidBlobPath(_))
    ));
    // A loose link never falls back to the pack, even when the pack holds the name.
    let own = tempfile::tempdir().unwrap();
    thread_with_pack(own.path(), &content);
    std::os::unix::fs::symlink("/etc/hosts", own.path().join(BLOB_DIR).join(&name)).unwrap();
    assert!(matches!(
        read_blob(own.path(), &format!("blobs/{name}")),
        Err(StoreError::InvalidBlobPath(_))
    ));
}

#[cfg(unix)]
#[test]
fn a_fifo_in_place_of_the_pack_or_a_blob_fails_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(BLOB_DIR)).unwrap();
    for name in [PACK_FILE, "fifo-0123abcd.txt"] {
        let path = std::ffi::CString::new(
            dir.path()
                .join(BLOB_DIR)
                .join(name)
                .to_str()
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }
    // Falls back to the pack (a FIFO): refused as damage, at once.
    assert!(matches!(
        read_blob(dir.path(), "blobs/absent-00000000.txt"),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData
    ));
    // A FIFO under a blob name is not a blob.
    assert!(matches!(
        read_blob(dir.path(), "blobs/fifo-0123abcd.txt"),
        Err(StoreError::InvalidBlobPath(_))
    ));
}
