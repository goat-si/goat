//! Finding the shared index a split git index names.
//!
//! Git's index format (gitformat-index): a header, the entries, extensions, and a trailing hash. The
//! `link` extension starts with the hash of the shared index, whose file is `sharedindex.<hash>`
//! beside the index. An all-zero hash means the index is not split.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

/// The `sharedindex.<oid>` file name the index copy at `copy` refers to.
///
/// An index this reader does not know (a later format version) counts as not split unless shared
/// index files lie beside the live index; then the copy cannot be trusted and this is an error.
pub(super) fn shared_index_name(copy: &Path, source_index: &Path) -> io::Result<Option<String>> {
    let len = fs::metadata(copy)?.len();
    // The index does not say which hash the repository uses, and only the right length parses.
    for hash_len in [20, 32] {
        match linked_oid(&mut BufReader::new(File::open(copy)?), len, hash_len) {
            Ok(oid) => return Ok(oid.map(|oid| format!("sharedindex.{oid}"))),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) => {}
            Err(err) => return Err(err),
        }
    }
    if has_shared_index_files(source_index)? {
        return Err(malformed());
    }
    Ok(None)
}

fn malformed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unreadable git index")
}

fn has_shared_index_files(source_index: &Path) -> io::Result<bool> {
    let Some(dir) = source_index.parent() else {
        return Ok(false);
    };
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        if name.as_encoded_bytes().starts_with(b"sharedindex.") {
            return Ok(true);
        }
    }
    Ok(false)
}

fn skip(reader: &mut BufReader<File>, bytes: u64) -> io::Result<()> {
    reader.seek_relative(i64::try_from(bytes).map_err(|_| malformed())?)
}

fn array<const N: usize>(reader: &mut BufReader<File>) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Reads to the NUL that ends a path and returns the bytes read, the NUL included.
fn skip_path(reader: &mut BufReader<File>, scratch: &mut Vec<u8>) -> io::Result<u64> {
    scratch.clear();
    let read = reader.read_until(0, scratch)?;
    if scratch.last() != Some(&0) {
        return Err(malformed());
    }
    Ok(read as u64)
}

/// The hash in the `link` extension of an index of `len` bytes with `hash_len`-byte object ids.
fn linked_oid(
    reader: &mut BufReader<File>,
    len: u64,
    hash_len: usize,
) -> io::Result<Option<String>> {
    let end = len.checked_sub(hash_len as u64).ok_or_else(malformed)?;
    let signature: [u8; 4] = array(reader)?;
    let version = u32::from_be_bytes(array(reader)?);
    let entries = u32::from_be_bytes(array(reader)?);
    if signature != *b"DIRC" || !(2..=4).contains(&version) {
        return Err(malformed());
    }
    let mut at = 12;
    let mut scratch = Vec::new();
    // 40 bytes of stat data, the object id and the flags.
    let mut fixed = vec![0; 40 + hash_len + 2];
    for _ in 0..entries {
        reader.read_exact(&mut fixed)?;
        let flags = u16::from_be_bytes([fixed[fixed.len() - 2], fixed[fixed.len() - 1]]);
        let mut size = fixed.len() as u64;
        if version >= 3 && flags & 0x4000 != 0 {
            skip(reader, 2)?;
            size += 2;
        }
        if version == 4 {
            // A variable-length count of bytes shared with the previous path, then the rest.
            loop {
                let [byte] = array(reader)?;
                size += 1;
                if byte & 0x80 == 0 {
                    break;
                }
            }
            size += skip_path(reader, &mut scratch)?;
        } else {
            // The path, then 1 to 8 NULs up to a multiple of 8 bytes. A length of 0xFFF is a floor.
            let stored = u64::from(flags & 0xFFF);
            let (path, read) = if stored == 0xFFF {
                let read = skip_path(reader, &mut scratch)?;
                (read - 1, read)
            } else {
                (stored, 0)
            };
            let padded = (size + path + 8) & !7;
            skip(reader, padded - size - read)?;
            size = padded;
        }
        at += size;
        if at > end {
            return Err(malformed());
        }
    }
    let mut linked = None;
    while at < end {
        let signature: [u8; 4] = array(reader)?;
        let size = u64::from(u32::from_be_bytes(array(reader)?));
        at += 8 + size;
        if at > end {
            return Err(malformed());
        }
        let mut rest = size;
        if signature == *b"link" {
            let mut oid = vec![0; hash_len];
            rest = size.checked_sub(hash_len as u64).ok_or_else(malformed)?;
            reader.read_exact(&mut oid)?;
            if oid.iter().any(|byte| *byte != 0) {
                linked = Some(oid.iter().map(|byte| format!("{byte:02x}")).collect());
            }
        }
        skip(reader, rest)?;
    }
    if at != end {
        return Err(malformed());
    }
    Ok(linked)
}
