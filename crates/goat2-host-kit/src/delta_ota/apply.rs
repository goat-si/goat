//! Fail-closed streaming patcher with pre-image/post-image SHA-256 verification, strict resource
//! limits, zero-TOCTOU descriptor pinning, and atomic sibling publication.

use super::format::{
    CompressionKind, DELTA_HEADER_LEN, DeltaHeader, OP_ADD, OP_COPY, OP_INSERT,
    classify_stream_io_error, read_exact_or_corrupt, read_varint_u64,
};
use super::fs_guard::{
    IO_CHUNK_BYTES, TempFileGuard, hash_stream_bounded, open_regular_file_nofollow,
    validate_and_plan_output,
};
use super::{
    DeltaDescriptor, DeltaError, DeltaLimits, decode_sha256_hex, encode_sha256_hex, sha256_bytes,
};
use crate::durable_fs;
use flate2::bufread::ZlibDecoder;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::fs;
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Verification pins and resource limits for patch application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOptions {
    pub limits: DeltaLimits,
    /// Optional pinned SHA-256 of the patch file (verified on the opened fd before decompression).
    pub expected_patch_sha256: Option<[u8; 32]>,
    /// Optional pinned exact byte length of the patch file.
    pub expected_patch_size: Option<u64>,
    /// Optional pinned SHA-256 of the installed base artifact.
    pub expected_base_sha256: Option<[u8; 32]>,
    /// Optional pinned SHA-256 of the reconstructed target artifact.
    pub expected_target_sha256: Option<[u8; 32]>,
    /// Optional pinned exact byte length of the reconstructed target artifact.
    pub expected_target_size: Option<u64>,
    /// Optional POSIX permissions applied before atomic rename on Unix (defaults to `0o600`).
    pub unix_mode: Option<u32>,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            limits: DeltaLimits::default(),
            expected_patch_sha256: None,
            expected_patch_size: None,
            expected_base_sha256: None,
            expected_target_sha256: None,
            expected_target_size: None,
            unix_mode: Some(0o600),
        }
    }
}

impl ApplyOptions {
    /// Constructs [`ApplyOptions`] pinning all cryptographic digests and sizes from a validated
    /// signed [`DeltaDescriptor`] so patch verification and application share a single open fd.
    pub fn from_descriptor(
        descriptor: &DeltaDescriptor,
        limits: DeltaLimits,
    ) -> Result<Self, DeltaError> {
        descriptor.validate()?;
        Ok(Self {
            limits,
            expected_patch_sha256: Some(decode_sha256_hex(&descriptor.patch_sha256)?),
            expected_patch_size: Some(descriptor.patch_size),
            expected_base_sha256: Some(decode_sha256_hex(&descriptor.base_sha256)?),
            expected_target_sha256: Some(decode_sha256_hex(&descriptor.target_sha256)?),
            expected_target_size: Some(descriptor.target_size),
            unix_mode: Some(0o600),
        })
    }
}

/// Verified metadata returned after a delta patch has been reconstructed and published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub base_size: u64,
    pub target_size: u64,
    pub patch_size: u64,
    pub op_count: u64,
    pub target_sha256: [u8; 32],
    pub patch_sha256: [u8; 32],
}

/// Applies `patch` to `base` in memory using the same fail-closed verification and bounds checks
/// as [`apply_delta_file`].
pub fn apply_delta_bytes(
    base: &[u8],
    patch: &[u8],
    options: &ApplyOptions,
) -> Result<(Vec<u8>, ApplyOutcome), DeltaError> {
    let patch_size = patch.len() as u64;
    if patch_size > options.limits.max_patch_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "patch size {patch_size} exceeds max_patch_bytes {}",
            options.limits.max_patch_bytes
        )));
    }
    if let Some(expected_len) = options.expected_patch_size
        && patch_size != expected_len
    {
        return Err(DeltaError::CorruptPatch(format!(
            "patch size {patch_size} does not match expected {expected_len}"
        )));
    }
    let patch_sha256 = sha256_bytes(patch);
    if let Some(expected_patch) = options.expected_patch_sha256
        && patch_sha256 != expected_patch
    {
        return Err(DeltaError::PatchDigestMismatch {
            expected_sha256: encode_sha256_hex(&expected_patch),
            actual_sha256: encode_sha256_hex(&patch_sha256),
        });
    }

    let mut patch_cursor = HashingReader::new(Cursor::new(patch));
    let header = DeltaHeader::read_from(&mut patch_cursor)?;
    validate_header_and_pins(&header, patch_size, options)?;

    let actual_base_size = base.len() as u64;
    let actual_base_sha256 = sha256_bytes(base);
    verify_base_preimage(&header, actual_base_size, actual_base_sha256, options)?;

    let mut base_cursor = Cursor::new(base);
    let mut output = Vec::new();
    let outcome = execute_streaming_patch(
        &mut base_cursor,
        patch_cursor,
        &mut output,
        &header,
        patch_size,
        patch_sha256,
        options,
    )?;
    Ok((output, outcome))
}

/// Applies a `G2DT` patch file at `patch_path` against the installed regular file at `base_path`,
/// streaming the reconstructed target to a private sibling temp file beside `output_path` and
/// publishing it atomically only after exact `target_size` and `target_sha256` verification.
///
/// On any error, the temporary file is closed and deleted; `output_path` is never partially
/// written or corrupted.
pub fn apply_delta_file(
    base_path: &Path,
    patch_path: &Path,
    output_path: &Path,
    options: &ApplyOptions,
) -> Result<ApplyOutcome, DeltaError> {
    let (parent_dir, tmp_path) = validate_and_plan_output(output_path)?;

    // 1. Open patch file safely (no symlinks, no FIFOs) and hash before touching decompression.
    let mut patch_file = open_regular_file_nofollow(patch_path, "patch file")?;
    let patch_meta_len = patch_file.metadata()?.len();
    if patch_meta_len > options.limits.max_patch_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "patch size {patch_meta_len} exceeds max_patch_bytes {}",
            options.limits.max_patch_bytes
        )));
    }
    if let Some(expected_len) = options.expected_patch_size
        && patch_meta_len != expected_len
    {
        return Err(DeltaError::CorruptPatch(format!(
            "patch size {patch_meta_len} does not match expected {expected_len}"
        )));
    }
    let (patch_size, patch_sha256) = hash_stream_bounded(
        &mut patch_file,
        options.limits.max_patch_bytes,
        "patch file",
    )?;
    if let Some(expected_len) = options.expected_patch_size
        && patch_size != expected_len
    {
        return Err(DeltaError::CorruptPatch(format!(
            "patch size {patch_size} does not match expected {expected_len}"
        )));
    }
    if let Some(expected_patch) = options.expected_patch_sha256
        && patch_sha256 != expected_patch
    {
        return Err(DeltaError::PatchDigestMismatch {
            expected_sha256: encode_sha256_hex(&expected_patch),
            actual_sha256: encode_sha256_hex(&patch_sha256),
        });
    }
    patch_file.seek(SeekFrom::Start(0))?;

    // 2. Parse header from the single open patch fd wrapped in a second-pass HashingReader.
    let mut hashing_patch = HashingReader::new(patch_file);
    let header = DeltaHeader::read_from(&mut hashing_patch)?;
    validate_header_and_pins(&header, patch_size, options)?;

    // 3. Open base file safely and verify exact pre-image size & SHA-256 BEFORE creating temp file.
    let mut base_file = open_regular_file_nofollow(base_path, "base file")?;
    let base_meta_len = base_file.metadata()?.len();
    if base_meta_len > options.limits.max_base_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "base size {base_meta_len} exceeds max_base_bytes {}",
            options.limits.max_base_bytes
        )));
    }
    if base_meta_len != header.base_size {
        return Err(DeltaError::BaseMismatch {
            expected_size: header.base_size,
            actual_size: base_meta_len,
            expected_sha256: encode_sha256_hex(&header.base_sha256),
            actual_sha256: String::from("<size-mismatch>"),
        });
    }
    let (actual_base_size, actual_base_sha256) =
        hash_stream_bounded(&mut base_file, header.base_size, "base file").map_err(
            |err| match err {
                DeltaError::LimitExceeded(_) => DeltaError::BaseMismatch {
                    expected_size: header.base_size,
                    actual_size: header.base_size.saturating_add(1),
                    expected_sha256: encode_sha256_hex(&header.base_sha256),
                    actual_sha256: String::from("<grew-during-read>"),
                },
                other => other,
            },
        )?;
    verify_base_preimage(&header, actual_base_size, actual_base_sha256, options)?;

    // 4. Create exclusive private sibling temp file guarded by RAII cleanup.
    let mut temp_guard = TempFileGuard::create_exclusive(tmp_path)?;
    let temp_file = temp_guard.file_mut()?;
    let mut writer = BufWriter::with_capacity(IO_CHUNK_BYTES, temp_file);

    let outcome = execute_streaming_patch(
        &mut base_file,
        hashing_patch,
        &mut writer,
        &header,
        patch_size,
        patch_sha256,
        options,
    )?;

    writer.flush()?;
    drop(writer);

    // 5. Apply optional Unix permissions, sync file durably, and close ALL handles BEFORE rename
    //    so in-place aliasing (`output_path == base_path`) succeeds on Windows and Unix alike.
    #[cfg(unix)]
    if let Some(mode) = options.unix_mode
        && mode != 0o600
    {
        use std::os::unix::fs::PermissionsExt;
        temp_guard
            .file_mut()?
            .set_permissions(fs::Permissions::from_mode(mode))?;
    }
    durable_fs::sync_file_durable(temp_guard.file_ref()?)?;
    drop(base_file);
    temp_guard.close_file();

    durable_fs::rename_durable(temp_guard.path(), output_path)?;
    temp_guard.disarm();
    durable_fs::sync_parent_dir(parent_dir)?;

    Ok(outcome)
}

fn validate_header_and_pins(
    header: &DeltaHeader,
    patch_size: u64,
    options: &ApplyOptions,
) -> Result<(), DeltaError> {
    if header.base_size > options.limits.max_base_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "header base_size {} exceeds max_base_bytes {}",
            header.base_size, options.limits.max_base_bytes
        )));
    }
    if header.target_size > options.limits.max_output_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "header target_size {} exceeds max_output_bytes {}",
            header.target_size, options.limits.max_output_bytes
        )));
    }
    if header.op_count > options.limits.max_ops {
        return Err(DeltaError::LimitExceeded(format!(
            "header op_count {} exceeds max_ops {}",
            header.op_count, options.limits.max_ops
        )));
    }
    let expected_total = (DELTA_HEADER_LEN as u64)
        .checked_add(header.payload_len)
        .ok_or_else(|| DeltaError::CorruptPatch("header payload_len overflow".into()))?;
    if expected_total != patch_size {
        return Err(DeltaError::CorruptPatch(format!(
            "patch framing mismatch: header expects {expected_total} bytes, actual {patch_size}"
        )));
    }
    if header.op_count == 0 && header.target_size > 0 {
        return Err(DeltaError::CorruptPatch(
            "non-empty target declares zero delta ops".into(),
        ));
    }
    if let Some(expected_base) = options.expected_base_sha256
        && header.base_sha256 != expected_base
    {
        return Err(DeltaError::BaseMismatch {
            expected_size: header.base_size,
            actual_size: header.base_size,
            expected_sha256: encode_sha256_hex(&expected_base),
            actual_sha256: encode_sha256_hex(&header.base_sha256),
        });
    }
    if let Some(expected_target_size) = options.expected_target_size
        && header.target_size != expected_target_size
    {
        return Err(DeltaError::TargetMismatch {
            expected_size: expected_target_size,
            actual_size: header.target_size,
            expected_sha256: options
                .expected_target_sha256
                .map(|d| encode_sha256_hex(&d))
                .unwrap_or_else(|| encode_sha256_hex(&header.target_sha256)),
            actual_sha256: encode_sha256_hex(&header.target_sha256),
        });
    }
    if let Some(expected_target) = options.expected_target_sha256
        && header.target_sha256 != expected_target
    {
        return Err(DeltaError::TargetMismatch {
            expected_size: header.target_size,
            actual_size: header.target_size,
            expected_sha256: encode_sha256_hex(&expected_target),
            actual_sha256: encode_sha256_hex(&header.target_sha256),
        });
    }
    Ok(())
}

fn verify_base_preimage(
    header: &DeltaHeader,
    actual_base_size: u64,
    actual_base_sha256: [u8; 32],
    options: &ApplyOptions,
) -> Result<(), DeltaError> {
    let expected_sha = options.expected_base_sha256.unwrap_or(header.base_sha256);
    if actual_base_size != header.base_size || actual_base_sha256 != expected_sha {
        return Err(DeltaError::BaseMismatch {
            expected_size: header.base_size,
            actual_size: actual_base_size,
            expected_sha256: encode_sha256_hex(&expected_sha),
            actual_sha256: encode_sha256_hex(&actual_base_sha256),
        });
    }
    Ok(())
}

fn execute_streaming_patch<B, P, W>(
    base: &mut B,
    hashing_patch: HashingReader<P>,
    output: &mut W,
    header: &DeltaHeader,
    patch_size: u64,
    expected_patch_sha256: [u8; 32],
    options: &ApplyOptions,
) -> Result<ApplyOutcome, DeltaError>
where
    B: Read + Seek,
    P: Read,
    W: Write,
{
    let mut out_hasher = Sha256::new();
    let mut emitted: u64 = 0;

    let pass_patch_sha256 = match header.compression {
        CompressionKind::None => {
            let take = hashing_patch.take(header.payload_len);
            let mut bounded =
                BoundedDecompressReader::new(take, options.limits.max_decompressed_bytes);
            apply_op_stream(
                base,
                &mut bounded,
                output,
                &mut out_hasher,
                header,
                options.limits.max_output_bytes,
                &mut emitted,
            )?;
            assert_stream_eof(
                &mut bounded,
                "trailing bytes in uncompressed delta op stream",
            )?;
            let read_bytes = bounded.bytes_read();
            let take = bounded.into_inner();
            if read_bytes != header.payload_len || take.limit() != 0 {
                return Err(DeltaError::CorruptPatch(
                    "uncompressed delta payload length mismatch".into(),
                ));
            }
            take.into_inner().finalize_sha256()
        }
        CompressionKind::Zlib => {
            let take = hashing_patch.take(header.payload_len);
            let buf_reader = BufReader::with_capacity(IO_CHUNK_BYTES, take);
            let decoder = ZlibDecoder::new(buf_reader);
            let mut bounded =
                BoundedDecompressReader::new(decoder, options.limits.max_decompressed_bytes);
            apply_op_stream(
                base,
                &mut bounded,
                output,
                &mut out_hasher,
                header,
                options.limits.max_output_bytes,
                &mut emitted,
            )?;
            // Sentinel read forces full Zlib Adler-32 trailer check and catches trailing decompressed bytes.
            assert_stream_eof(
                &mut bounded,
                "trailing bytes in decompressed delta op stream",
            )?;
            let decoder = bounded.into_inner();
            let total_in = decoder.total_in();
            let buf_reader = decoder.into_inner();
            let buffered_rem = buf_reader.buffer().len() as u64;
            let take = buf_reader.into_inner();
            if total_in != header.payload_len || buffered_rem != 0 || take.limit() != 0 {
                return Err(DeltaError::CorruptPatch(
                    "trailing or unconsumed compressed bytes inside delta payload".into(),
                ));
            }
            take.into_inner().finalize_sha256()
        }
    };

    if pass_patch_sha256 != expected_patch_sha256 {
        return Err(DeltaError::PatchDigestMismatch {
            expected_sha256: encode_sha256_hex(&expected_patch_sha256),
            actual_sha256: encode_sha256_hex(&pass_patch_sha256),
        });
    }

    let actual_target_sha256: [u8; 32] = out_hasher.finalize().into();
    let expected_target_sha256 = options
        .expected_target_sha256
        .unwrap_or(header.target_sha256);
    if emitted != header.target_size || actual_target_sha256 != expected_target_sha256 {
        return Err(DeltaError::TargetMismatch {
            expected_size: header.target_size,
            actual_size: emitted,
            expected_sha256: encode_sha256_hex(&expected_target_sha256),
            actual_sha256: encode_sha256_hex(&actual_target_sha256),
        });
    }

    Ok(ApplyOutcome {
        base_size: header.base_size,
        target_size: emitted,
        patch_size,
        op_count: header.op_count,
        target_sha256: actual_target_sha256,
        patch_sha256: pass_patch_sha256,
    })
}

fn apply_op_stream<B, R, W>(
    base: &mut B,
    ops: &mut R,
    output: &mut W,
    out_hasher: &mut Sha256,
    header: &DeltaHeader,
    max_output_bytes: u64,
    emitted: &mut u64,
) -> Result<(), DeltaError>
where
    B: Read + Seek,
    R: Read,
    W: Write,
{
    let mut base_buf = vec![0u8; IO_CHUNK_BYTES];
    let mut patch_buf = vec![0u8; IO_CHUNK_BYTES];

    for _ in 0..header.op_count {
        let mut tag = [0u8; 1];
        read_exact_or_corrupt(ops, &mut tag, "truncated delta op tag")?;
        match tag[0] {
            OP_COPY => {
                let base_offset = read_varint_u64(ops)?;
                let len = read_varint_u64(ops)?;
                validate_op_bounds(
                    Some(base_offset),
                    len,
                    header.base_size,
                    header.target_size,
                    max_output_bytes,
                    *emitted,
                )?;
                base.seek(SeekFrom::Start(base_offset))?;
                let mut rem = len;
                while rem > 0 {
                    let chunk = rem.min(IO_CHUNK_BYTES as u64) as usize;
                    read_exact_or_corrupt(
                        base,
                        &mut base_buf[..chunk],
                        "unexpected EOF reading base during Copy",
                    )?;
                    output.write_all(&base_buf[..chunk])?;
                    out_hasher.update(&base_buf[..chunk]);
                    rem -= chunk as u64;
                }
                *emitted += len;
            }
            OP_INSERT => {
                let len = read_varint_u64(ops)?;
                validate_op_bounds(
                    None,
                    len,
                    header.base_size,
                    header.target_size,
                    max_output_bytes,
                    *emitted,
                )?;
                let mut rem = len;
                while rem > 0 {
                    let chunk = rem.min(IO_CHUNK_BYTES as u64) as usize;
                    read_exact_or_corrupt(
                        ops,
                        &mut patch_buf[..chunk],
                        "truncated literal bytes in Insert op",
                    )?;
                    output.write_all(&patch_buf[..chunk])?;
                    out_hasher.update(&patch_buf[..chunk]);
                    rem -= chunk as u64;
                }
                *emitted += len;
            }
            OP_ADD => {
                let base_offset = read_varint_u64(ops)?;
                let len = read_varint_u64(ops)?;
                validate_op_bounds(
                    Some(base_offset),
                    len,
                    header.base_size,
                    header.target_size,
                    max_output_bytes,
                    *emitted,
                )?;
                base.seek(SeekFrom::Start(base_offset))?;
                let mut rem = len;
                while rem > 0 {
                    let chunk = rem.min(IO_CHUNK_BYTES as u64) as usize;
                    read_exact_or_corrupt(
                        base,
                        &mut base_buf[..chunk],
                        "unexpected EOF reading base during Add",
                    )?;
                    read_exact_or_corrupt(
                        ops,
                        &mut patch_buf[..chunk],
                        "truncated residual bytes in Add op",
                    )?;
                    for i in 0..chunk {
                        patch_buf[i] = base_buf[i].wrapping_add(patch_buf[i]);
                    }
                    output.write_all(&patch_buf[..chunk])?;
                    out_hasher.update(&patch_buf[..chunk]);
                    rem -= chunk as u64;
                }
                *emitted += len;
            }
            unknown => {
                return Err(DeltaError::CorruptPatch(format!(
                    "unknown delta opcode: {unknown:#x}"
                )));
            }
        }
    }
    Ok(())
}

fn validate_op_bounds(
    base_offset: Option<u64>,
    len: u64,
    base_size: u64,
    target_size: u64,
    max_output_bytes: u64,
    emitted: u64,
) -> Result<(), DeltaError> {
    if len == 0 {
        return Err(DeltaError::CorruptPatch(
            "zero-length delta op is forbidden".into(),
        ));
    }
    if let Some(offset) = base_offset {
        let base_end = offset.checked_add(len).ok_or_else(|| {
            DeltaError::CorruptPatch("base offset + length integer overflow".into())
        })?;
        if base_end > base_size {
            return Err(DeltaError::CorruptPatch(format!(
                "base range {offset}..{base_end} exceeds base_size {base_size}"
            )));
        }
    }
    let next_emitted = emitted
        .checked_add(len)
        .ok_or_else(|| DeltaError::CorruptPatch("output length integer overflow".into()))?;
    if next_emitted > max_output_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "output length {next_emitted} exceeds max_output_bytes {max_output_bytes}"
        )));
    }
    if next_emitted > target_size {
        return Err(DeltaError::CorruptPatch(format!(
            "op stream writes {next_emitted} bytes, exceeding header target_size {target_size}"
        )));
    }
    Ok(())
}

fn assert_stream_eof<R: Read>(reader: &mut R, msg: &str) -> Result<(), DeltaError> {
    let mut sentinel = [0u8; 1];
    loop {
        match reader.read(&mut sentinel) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err(DeltaError::CorruptPatch(msg.into())),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(classify_stream_io_error(err)),
        }
    }
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finalize_sha256(self) -> [u8; 32] {
        self.hasher.finalize().into()
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

struct BoundedDecompressReader<R> {
    inner: R,
    read: u64,
    max: u64,
}

impl<R> BoundedDecompressReader<R> {
    fn new(inner: R, max: u64) -> Self {
        Self {
            inner,
            read: 0,
            max,
        }
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for BoundedDecompressReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let remaining = self.max.saturating_sub(self.read);
        let cap = if remaining == 0 {
            // Allow probing 1 extra byte to distinguish clean EOF from limit overflow.
            1
        } else {
            (remaining.min(buf.len() as u64)) as usize
        };
        let n = self.inner.read(&mut buf[..cap])?;
        if n == 0 {
            return Ok(0);
        }
        let next = self
            .read
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::other("decompressed limit exceeded (counter overflow)"))?;
        if next > self.max {
            return Err(io::Error::other(format!(
                "decompressed limit exceeded: {next} > {}",
                self.max
            )));
        }
        self.read = next;
        Ok(n)
    }
}
