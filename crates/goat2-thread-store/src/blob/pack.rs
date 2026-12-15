//! Cold blob packs: the tool output and patch blobs of an idle thread, sealed into one indexed
//! zstd file inside its `blobs/` folder so thousands of small `.txt` files become one.
//!
//! Layout of [PACK_FILE] (version 1, all integers little-endian):
//!
//! ```text
//! MAGIC (8)  chunk frames ...  index frame  index_offset u64  index_len u64  MAGIC (8)
//! ```
//!
//! Each chunk is one zstd frame (with checksum) holding the bytes of whole blobs back to back, about
//! [CHUNK_TARGET] bytes per chunk, so one read decompresses at most one chunk. The index is a zstd
//! frame of JSON: the chunks' `[offset, compressed, decompressed]` and per blob name its
//! `[chunk, offset, length]` inside the decompressed chunk. Every offset and length is checked
//! against the file before anything is read, and a chunk is decompressed whole (its size and frame
//! checksum verified) before a blob is cut from it: a damaged pack fails closed with an error and
//! never returns other bytes.
//!
//! The pack's name starts with a dot, which [super::io::valid_blob_name] refuses, so no `BlobRef`
//! can address the pack itself. A new pack is written as a `.partial`, read back and compared in
//! full, synced and renamed into place; only then are the loose files it holds unlinked. A crash at
//! any point leaves every blob readable from its loose file, the pack, or both (same bytes).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{random_hex, sync_dir};

/// The pack's file name inside `<thread>/blobs/`.
pub const PACK_FILE: &str = ".pack-v1.gpk";
const PARTIAL_PREFIX: &str = ".pack-v1.";
const PARTIAL_SUFFIX: &str = ".partial";
const MAGIC: &[u8; 8] = b"GOATBPK1";
const FOOTER_LEN: u64 = 8 + 8 + 8;
const LEVEL: i32 = 3;
/// Blobs are grouped into chunks of about this many decompressed bytes.
pub(crate) const CHUNK_TARGET: usize = 256 * 1024;
/// No chunk decompresses to more than this (a single blob larger than [CHUNK_TARGET] gets a chunk
/// of its own; the largest blob the store writes is far below it).
const MAX_CHUNK_BYTES: u64 = 128 * 1024 * 1024;
/// No index decompresses to more than this.
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
/// zstd window cap for every frame read here (frames written at level 3 use far less).
const MAX_WINDOW_LOG: u32 = 23;

#[derive(Debug, Serialize, Deserialize)]
struct IndexDoc {
    v: u32,
    /// `[offset, compressed length, decompressed length]` per chunk.
    chunks: Vec<(u64, u64, u64)>,
    /// Blob name -> `[chunk, offset, length]` inside the decompressed chunk.
    entries: BTreeMap<String, (u32, u64, u64)>,
}

fn corrupt(detail: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("blob pack is damaged: {detail}"),
    )
}

/// An open, checked pack.
pub(crate) struct Pack {
    file: File,
    index: IndexDoc,
}

impl Pack {
    /// Check the header, footer and index of an open pack file. Nothing in it is trusted before
    /// this returns.
    pub(crate) fn from_file(mut file: File) -> io::Result<Pack> {
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(corrupt("not a regular file"));
        }
        let len = meta.len();
        if len < MAGIC.len() as u64 + FOOTER_LEN {
            return Err(corrupt("shorter than its header and footer"));
        }
        let mut head = [0u8; 8];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut head)?;
        if &head != MAGIC {
            return Err(corrupt("bad header"));
        }
        let mut footer = [0u8; FOOTER_LEN as usize];
        file.seek(SeekFrom::Start(len - FOOTER_LEN))?;
        file.read_exact(&mut footer)?;
        if &footer[16..] != MAGIC {
            return Err(corrupt("bad footer"));
        }
        let index_offset = u64::from_le_bytes(footer[..8].try_into().map_err(corrupt)?);
        let index_len = u64::from_le_bytes(footer[8..16].try_into().map_err(corrupt)?);
        let index_end = index_offset
            .checked_add(index_len)
            .ok_or_else(|| corrupt("index range overflows"))?;
        if index_offset < MAGIC.len() as u64
            || index_end != len - FOOTER_LEN
            || index_len == 0
            || index_len > MAX_INDEX_BYTES
        {
            return Err(corrupt("index range is outside the file"));
        }
        let raw = decompress_range(&mut file, index_offset, index_len, MAX_INDEX_BYTES)?;
        let index: IndexDoc = serde_json::from_slice(&raw).map_err(corrupt)?;
        if index.v != 1 {
            return Err(corrupt(format!("unknown version {}", index.v)));
        }
        let mut expected = MAGIC.len() as u64;
        for &(offset, clen, ulen) in &index.chunks {
            if offset != expected || clen == 0 || ulen > MAX_CHUNK_BYTES {
                return Err(corrupt("chunk table does not tile the file"));
            }
            expected = offset
                .checked_add(clen)
                .ok_or_else(|| corrupt("chunk range overflows"))?;
        }
        if expected != index_offset {
            return Err(corrupt("chunks do not end where the index starts"));
        }
        for (name, &(chunk, offset, length)) in &index.entries {
            let Some(&(_, _, ulen)) = index.chunks.get(chunk as usize) else {
                return Err(corrupt(format!("{name} names a missing chunk")));
            };
            if offset.checked_add(length).is_none_or(|end| end > ulen)
                || !super::io::valid_blob_name(name)
            {
                return Err(corrupt(format!("{name} is outside its chunk")));
            }
        }
        Ok(Pack { file, index })
    }

    /// Open `blobs/` [PACK_FILE] of `thread_dir` without following links. None when there is no
    /// pack (or no blobs folder).
    pub(crate) fn open(thread_dir: &Path) -> crate::Result<Option<Pack>> {
        let dir = thread_dir.join(super::BLOB_DIR);
        match super::io::open_no_follow(&dir, PACK_FILE, PACK_FILE) {
            Ok(file) => Ok(Some(Pack::from_file(file)?)),
            Err(crate::StoreError::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn len_of(&self, name: &str) -> Option<u64> {
        self.index.entries.get(name).map(|&(_, _, length)| length)
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.index.entries.keys().map(String::as_str)
    }

    #[cfg(test)]
    pub(crate) fn entry_count(&self) -> usize {
        self.index.entries.len()
    }

    /// The bytes of blob `name`, None when the pack does not hold it.
    pub(crate) fn read(&mut self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(&(chunk, offset, length)) = self.index.entries.get(name) else {
            return Ok(None);
        };
        let (chunk_offset, clen, ulen) = self.index.chunks[chunk as usize];
        let bytes = decompress_range(&mut self.file, chunk_offset, clen, ulen)?;
        if bytes.len() as u64 != ulen {
            return Err(corrupt(format!(
                "chunk {chunk} holds {} bytes, its index says {ulen}",
                bytes.len()
            )));
        }
        let start = usize::try_from(offset).map_err(corrupt)?;
        let end = usize::try_from(offset + length).map_err(corrupt)?;
        Ok(Some(bytes[start..end].to_vec()))
    }

    /// Every blob in the pack, in name order.
    pub(crate) fn read_all(&mut self) -> io::Result<BTreeMap<String, Vec<u8>>> {
        let mut by_chunk: BTreeMap<u32, Vec<(String, u64, u64)>> = BTreeMap::new();
        for (name, &(chunk, offset, length)) in &self.index.entries {
            by_chunk
                .entry(chunk)
                .or_default()
                .push((name.clone(), offset, length));
        }
        let mut out = BTreeMap::new();
        for (chunk, names) in by_chunk {
            let (chunk_offset, clen, ulen) = self.index.chunks[chunk as usize];
            let bytes = decompress_range(&mut self.file, chunk_offset, clen, ulen)?;
            if bytes.len() as u64 != ulen {
                return Err(corrupt(format!("chunk {chunk} has the wrong length")));
            }
            for (name, offset, length) in names {
                let start = usize::try_from(offset).map_err(corrupt)?;
                let end = usize::try_from(offset + length).map_err(corrupt)?;
                out.insert(name, bytes[start..end].to_vec());
            }
        }
        Ok(out)
    }
}

/// Decompress the zstd frame at `[offset, offset + len)`, reading at most `max` bytes out of it
/// (one more is an error). Anything zstd refuses is reported as damage.
fn decompress_range(file: &mut File, offset: u64, len: u64, max: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let reader = (&mut *file).take(len);
    let mut decoder = zstd::stream::read::Decoder::new(reader).map_err(corrupt)?;
    decoder.window_log_max(MAX_WINDOW_LOG).map_err(corrupt)?;
    let mut out = Vec::new();
    decoder
        .take(max.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::Interrupted {
                e
            } else {
                corrupt(e)
            }
        })?;
    if out.len() as u64 > max {
        return Err(corrupt("a frame decompresses past its limit"));
    }
    Ok(out)
}

fn compress(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), LEVEL)?;
    encoder.include_checksum(true)?;
    encoder.write_all(bytes)?;
    encoder.finish()
}

/// Leftover `.partial` packs from an interrupted run, removed by the caller (under the thread's
/// lock, so no pack of this thread is being written).
pub(crate) fn remove_partials(blobs_dir: &Path) -> io::Result<usize> {
    let mut removed = 0;
    let entries = match fs::read_dir(blobs_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(PARTIAL_PREFIX)
            && name.ends_with(PARTIAL_SUFFIX)
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Write `blobs` (every blob the new pack holds, the old pack's included) as `blobs_dir`'s pack:
/// a `.partial` made with `create_new`, read back and compared blob by blob, synced, then renamed
/// over [PACK_FILE] and the folder synced. Returns the new pack's size. On any error the partial is
/// removed and the old pack (if any) is untouched.
pub(crate) fn write_pack(
    blobs_dir: &Path,
    blobs: &BTreeMap<String, Vec<u8>>,
    fsync: bool,
) -> io::Result<u64> {
    let partial = blobs_dir.join(format!("{PARTIAL_PREFIX}{}{PARTIAL_SUFFIX}", random_hex(8)));
    let result = write_partial(&partial, blobs, fsync).and_then(|len| {
        crate::fsutil::rename_durable(&partial, &blobs_dir.join(PACK_FILE))?;
        if fsync {
            sync_dir(blobs_dir)?;
        }
        Ok(len)
    });
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

fn write_partial(
    path: &PathBuf,
    blobs: &BTreeMap<String, Vec<u8>>,
    fsync: bool,
) -> io::Result<u64> {
    let mut out = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)?;
    out.write_all(MAGIC)?;
    let mut offset = MAGIC.len() as u64;
    let mut index = IndexDoc {
        v: 1,
        chunks: Vec::new(),
        entries: BTreeMap::new(),
    };
    let mut chunk: Vec<u8> = Vec::new();
    let mut flush_chunk =
        |chunk: &mut Vec<u8>, index: &mut IndexDoc, out: &mut File| -> io::Result<()> {
            if chunk.is_empty() {
                return Ok(());
            }
            let compressed = compress(chunk)?;
            out.write_all(&compressed)?;
            index
                .chunks
                .push((offset, compressed.len() as u64, chunk.len() as u64));
            offset += compressed.len() as u64;
            chunk.clear();
            Ok(())
        };
    for (name, bytes) in blobs {
        if !super::io::valid_blob_name(name) {
            return Err(io::Error::other(format!("{name} is not a blob name")));
        }
        if bytes.len() as u64 > MAX_CHUNK_BYTES {
            return Err(io::Error::other(format!("{name} is too large to pack")));
        }
        if !chunk.is_empty() && chunk.len() + bytes.len() > CHUNK_TARGET {
            flush_chunk(&mut chunk, &mut index, &mut out)?;
        }
        let chunk_no = u32::try_from(index.chunks.len()).map_err(io::Error::other)?;
        index.entries.insert(
            name.clone(),
            (chunk_no, chunk.len() as u64, bytes.len() as u64),
        );
        chunk.extend_from_slice(bytes);
    }
    flush_chunk(&mut chunk, &mut index, &mut out)?;
    let index_bytes = compress(&serde_json::to_vec(&index)?)?;
    let index_offset = offset;
    out.write_all(&index_bytes)?;
    out.write_all(&index_offset.to_le_bytes())?;
    out.write_all(&(index_bytes.len() as u64).to_le_bytes())?;
    out.write_all(MAGIC)?;
    out.flush()?;
    // Read the partial back through the same checks a reader makes, and compare every blob.
    let check = out.try_clone()?;
    let mut pack = Pack::from_file(check)?;
    let written = pack.read_all()?;
    if &written != blobs {
        return Err(io::Error::other(
            "the pack read back differs from its blobs",
        ));
    }
    if fsync {
        crate::fsutil::sync_file_durable(&out)?;
    }
    out.metadata().map(|m| m.len())
}
