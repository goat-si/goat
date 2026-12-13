//! BLAKE3 helpers with bounded worker count and bounded input byte limits.
//! Parallel hashing never uses more than four workers, and never more than the machine's
//! available parallelism. The blake3 crate is built without its rayon feature, so it does
//! not start a process-wide pool of its own.

use std::io::{self, Read};

pub const BLAKE3_MAX_THREADS: usize = 4;
/// Default cap for bounded hashing of untrusted or large inputs (64 MiB).
pub const BLAKE3_MAX_HASH_BYTES: u64 = 64 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HashCapError {
    pub limit: u64,
    pub observed: u64,
}

impl std::fmt::Display for HashCapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "input exceeded BLAKE3 hash byte cap ({} > {} bytes)",
            self.observed, self.limit
        )
    }
}

impl std::error::Error for HashCapError {}

#[derive(Debug)]
pub enum HashReaderError {
    TooLarge(HashCapError),
    Io(io::Error),
}

impl std::fmt::Display for HashReaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge(err) => err.fmt(f),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for HashReaderError {}

pub fn hash_workers() -> usize {
    let n = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    n.clamp(1, BLAKE3_MAX_THREADS)
}

pub fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// Hashes `bytes` with BLAKE3 only when `bytes.len() <= max_bytes`.
pub fn hash_bytes_bounded(bytes: &[u8], max_bytes: u64) -> Result<[u8; 32], HashCapError> {
    let len = bytes.len() as u64;
    if len > max_bytes {
        return Err(HashCapError {
            limit: max_bytes,
            observed: len,
        });
    }
    Ok(hash_bytes(bytes))
}

/// Streams `reader` into a BLAKE3 hasher in fixed 64 KiB chunks, stopping immediately if more
/// than `max_bytes` bytes are available (never buffering the whole stream in memory).
pub fn hash_reader_bounded(
    reader: impl Read,
    max_bytes: u64,
) -> Result<([u8; 32], u64), HashReaderError> {
    let mut limited = reader.take(max_bytes.saturating_add(1));
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; STREAM_CHUNK_BYTES];
    let mut total = 0u64;
    loop {
        let n = limited.read(&mut buf).map_err(HashReaderError::Io)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(HashReaderError::TooLarge(HashCapError {
                limit: max_bytes,
                observed: total,
            }));
        }
        hasher.update(&buf[..n]);
    }
    Ok((*hasher.finalize().as_bytes(), total))
}

/// Hashes each part independently. At most [hash_workers] parts are in flight.
pub fn hash_many(parts: &[&[u8]]) -> Vec<[u8; 32]> {
    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        return vec![hash_bytes(parts[0])];
    }
    let mut out = vec![[0u8; 32]; parts.len()];
    let workers = hash_workers().min(parts.len());
    let chunk = parts.len().div_ceil(workers);
    std::thread::scope(|scope| {
        for (part_chunk, out_chunk) in parts.chunks(chunk).zip(out.chunks_mut(chunk)) {
            scope.spawn(move || {
                for (part, slot) in part_chunk.iter().zip(out_chunk.iter_mut()) {
                    *slot = hash_bytes(part);
                }
            });
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_stay_within_the_cap() {
        let n = hash_workers();
        assert!((1..=BLAKE3_MAX_THREADS).contains(&n));
        let parallelism = std::thread::available_parallelism()
            .map(|v| v.get())
            .unwrap_or(1);
        assert!(n <= parallelism);
    }

    #[test]
    fn parallel_hash_matches_blake3_and_stays_under_the_cap() {
        let parts = [
            b"a".as_slice(),
            b"bb",
            b"ccc",
            b"dddd",
            b"eeeee",
            b"ffffff",
            b"ggggggg",
            b"hhhhhhhh",
        ];
        let got = hash_many(&parts);
        for (part, digest) in parts.iter().zip(got) {
            assert_eq!(digest, *blake3::hash(part).as_bytes());
        }
        assert_eq!(hash_bytes(b""), *blake3::hash(b"").as_bytes());
        assert_eq!(
            hash_many(&[b"single".as_slice()]),
            vec![hash_bytes(b"single")]
        );
    }

    #[test]
    fn bounded_bytes_and_reader_reject_oversized_inputs_without_full_read() {
        let payload = vec![0x42u8; 1024];
        assert_eq!(
            hash_bytes_bounded(&payload, 1024).unwrap(),
            hash_bytes(&payload)
        );
        let err = hash_bytes_bounded(&payload, 1023).unwrap_err();
        assert_eq!(err.limit, 1023);
        assert_eq!(err.observed, 1024);

        let (digest, len) = hash_reader_bounded(payload.as_slice(), 1024).unwrap();
        assert_eq!(len, 1024);
        assert_eq!(digest, hash_bytes(&payload));

        // Streaming reader rejects oversized input right after cap+1 bytes.
        let oversized = vec![0x55u8; 256 * 1024];
        let reader_err = hash_reader_bounded(oversized.as_slice(), 4096).unwrap_err();
        match reader_err {
            HashReaderError::TooLarge(cap) => {
                assert_eq!(cap.limit, 4096);
                assert!(cap.observed > 4096 && cap.observed <= 4097);
            }
            HashReaderError::Io(e) => panic!("unexpected io error: {e}"),
        }
    }
}
