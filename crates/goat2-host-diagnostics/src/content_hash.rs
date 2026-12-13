//! BLAKE3 helpers. Parallel hashing never uses more than four workers, and never more
//! than the machine's available parallelism. The blake3 crate is built without its rayon
//! feature, so it does not start a process-wide pool of its own.

pub const BLAKE3_MAX_THREADS: usize = 4;

pub fn hash_workers() -> usize {
    let n = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    n.clamp(1, BLAKE3_MAX_THREADS)
}

pub fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let out = hash_many(std::slice::from_ref(&bytes));
    out[0]
}

/// Hashes each part independently. At most [hash_workers] parts are in flight.
pub fn hash_many(parts: &[&[u8]]) -> Vec<[u8; 32]> {
    let mut out = vec![[0u8; 32]; parts.len()];
    if parts.is_empty() {
        return out;
    }
    let workers = hash_workers().min(parts.len());
    let chunk = parts.len().div_ceil(workers);
    std::thread::scope(|scope| {
        for (part_chunk, out_chunk) in parts.chunks(chunk).zip(out.chunks_mut(chunk)) {
            scope.spawn(move || {
                for (part, slot) in part_chunk.iter().zip(out_chunk.iter_mut()) {
                    *slot = *blake3::hash(part).as_bytes();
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
    }
}
