# Signed Binary Delta OTA Engine and Fail-Closed Streaming Patcher

## Plan and audit

Base `a80e8006ed2d3966d4bc2fbb53b51e29626ad519` (`origin/goat2`) on branch
`feat/ade-signed-binary-delta-ota-engine`. Work class: **C4** (OTA binary patching,
untrusted stream decoding, cryptographic manifest verification, atomic file publication).

- Place the self-contained delta engine in `crates/goat2-host-kit/src/delta_ota/`
  (`mod.rs`, `format.rs`, `diff.rs`, `apply.rs`, `fs_guard.rs`, `manifest.rs`, `tests.rs`)
  and re-export via `crates/goat2-host-kit/src/lib.rs`.
- Add `flate2 = "1"` (pure-Rust default `rust_backend`, already locked in `Cargo.lock` as
  `flate2 1.1.11` and used by sibling `goat2-host-*` crates) to
  `crates/goat2-host-kit/Cargo.toml` with zero new `[[package]]` entries in `Cargo.lock`.
- Bridge `SignedDeltaManifest` verification into `crates/goat2-host-service/src/update/`
  via a small additive `delta_manifest.rs` module and domain-context helpers
  (`verify_with_context`, `check_with_context`) in `pq.rs`. Leave `crates/goat2-host/`
  completely untouched (`+0L`) and avoid touching Windows relocation or staging/publish/run
  files in `crates/goat2-host-service/src/update/`.

### Independent A-Gate audit

Dispatched independent A-Gate review (`gemini-4-neon`, high reasoning effort). Verdict:
`PASS_WITH_CHANGES` (2 P0, 6 P1, 3 P2). All findings were folded into the implementation:

- **P0-1 (Unified signing envelope & anti-downgrade)**: Signed the full
  `SignedDeltaManifest` envelope via explicit `BTreeMap` canonical JSON with domain prefix
  `goat2-release-delta-manifest-v1\n` for both Ed25519 and ML-DSA-65 (FIPS 204 context
  `goat2-release-delta-manifest-v1`), plus `release_source::check_update_target`,
  `expected_to_version` pinning, channel consistency, duplicate `baseSha256` rejection,
  and a 64-descriptor cap.
- **P0-2 (Fail-closed fallback partitioning)**: Partitioned `DeltaError::should_fallback_to_full()`
  so cryptographic, post-quantum policy, SSRF/URL, rollback/channel, schema, and unsafe-path
  errors always hard-fail (`false`), while base mismatch, corrupt patch, or resource-limit
  failures allow safe full-installer fallback (`true`). Hardened `pq::check_with_context` to
  reject `(None, Policy::Require)` and contexts exceeding 255 bytes.
- **P1-3 (Strict Zlib Adler-32 and zero trailing bytes)**: Used
  `flate2::bufread::ZlibDecoder` over a `payload_len`-bounded `Take` reader, performing a
  sentinel EOF read after `op_count` ops and asserting `decoder.total_in() == header.payload_len`
  and zero remaining buffered or compressed bytes.
- **P1-4 (Incremental bounds & zero-TOCTOU pinning)**: Enforced checked per-op bounds on
  both base offsets and cumulative emitted output before executing each op; added
  `ApplyOptions::from_descriptor` pinning patch/base/target digests and sizes on the single
  opened patch fd with pre-decompress and apply-pass digest checks.
- **P1-5 (Cross-platform path safety & handle close ordering)**: Opened base and patch with
  `O_NOFOLLOW | O_NONBLOCK` on Unix and `FILE_FLAG_OPEN_REPARSE_POINT` +
  `FILE_ATTRIBUTE_REPARSE_POINT` rejection on Windows; closed all handles (`base_file`,
  `patch_file`, and `TempFileGuard`'s file) prior to `durable_fs::rename_durable` so
  in-place updates succeed on Windows and Unix alike.
- **P1-6/P1-7/P2 (URL policy, O(N) matcher, strict PEM & canonical varints)**: Enforced
  strict HTTPS / loopback-only URL validation plus `release_source::target_allowed`,
  bounded open-addressed rolling-hash index (`<= 4` probes, duplicate-hash stop, dynamic
  stride), strict PEM `strip_suffix("-----END PUBLIC KEY-----")`, and canonical LEB128
  boundary validation.

## Red before implementation

- Created `crates/goat2-host-kit/src/delta_ota/tests.rs` (10 unit tests covering round-trip
  diff/apply, >= 80% compression savings, shifted/inserted/deleted/swapped blocks,
  empty/identical/repetitive fixtures, atomic file publication, in-place aliasing,
  base/target/patch digest mismatches, corrupt headers/varints/overflows/trailing bytes,
  output & decompression bombs, symlink refusal, and canonical Ed25519 manifest signing)
  against fail-first stubs.
- `cargo test --locked -p goat2-host-kit delta_ota -- --nocapture` exited 101
  (0 passed, 10 failed on stub `UnsupportedVersion(0)`).

## Implementation summary

- **`G2DT` wire format (`crates/goat2-host-kit/src/delta_ota/format.rs`)**: Fixed 104-byte
  little-endian header (`G2DT` magic, version 1, compression kind `None`/`Zlib`, flags = 0,
  `base_sha256`, `base_size`, `target_sha256`, `target_size`, `op_count`, `payload_len`),
  canonical LEB128 `u64` varints, and `OP_COPY`, `OP_INSERT`, and `OP_ADD` opcodes.
- **Rolling-hash diff engine (`crates/goat2-host-kit/src/delta_ota/diff.rs`)**: 32-byte
  polynomial rolling hash with bounded open-addressed base index, backward/forward match
  extension, bytewise wrapping `OP_ADD` for short same-displacement edits, and Zlib
  op-stream compression. Achieves > 95% reduction (well above the 80% floor) on 512 KiB
  incompressible binary fixtures with small edits, insertions, deletions, and shifted blocks.
- **Fail-closed streaming patcher (`crates/goat2-host-kit/src/delta_ota/apply.rs`, `fs_guard.rs`)**:
  Verifies patch size/digest before decompression, verifies exact base pre-image size and
  SHA-256 before creating any temp file, streams ops using fixed 64 KiB buffers under
  `BoundedDecompressReader`, verifies post-image `target_size` and `target_sha256` before
  `durable_fs::{sync_file_durable, rename_durable, sync_parent_dir}`, and cleans up sibling
  temps via RAII `TempFileGuard` on any error.
- **Signed delta manifests (`crates/goat2-host-kit/src/delta_ota/manifest.rs`,
  `crates/goat2-host-service/src/update/delta_manifest.rs`, `pq.rs`)**: Canonical
  domain-separated signing payloads for `DeltaDescriptor` and `SignedDeltaManifest`,
  Ed25519 key-ring verification via `ring`, ML-DSA-65 verification via `pq::check_with_context`,
  origin-checked URL validation, and `evaluate_delta_update_plan` with fail-closed security
  rejection and clean `FallbackToFull` on unmatched bases.

## C-Gate review and fixes

Independent C-Gate security and diff review (`gemini-4-neon`, high reasoning effort) on
`8bbbf6702549` returned `CHANGES_REQUESTED` with 0 P0, 2 P1, and 4 P2 findings. All 6 were
resolved in the follow-up commit:

- **P1-1 (`expires_at` validation and enforcement)**: Validated `SignedDeltaManifest.expires_at`
  as a trimmed RFC 3339 timestamp (`<= 64` bytes) in `manifest.rs` via `chrono`, and enforced
  `expires_at > now` in `evaluate_delta_update_plan` (`DeltaError::TargetPolicyRejected`,
  `should_fallback_to_full() == false`) with deterministic `now_unix_millis` injection for tests.
- **P1-2 (`validate_delta_url` unspecified addresses)**: Rejected `0.0.0.0`, `::`, and
  `::ffff:0.0.0.0` across all URL schemes (including `https://`), with negative test coverage.
- **P2-1..P2-4**: Replaced `(rem as usize).min(IO_CHUNK_BYTES)` with 32-bit-safe
  `rem.min(IO_CHUNK_BYTES as u64) as usize` in `apply.rs`; added `min_serial` and
  `expected_platform` enforcement in `DeltaPlanRequest`; unified Ed25519 verification on
  `verify_ed25519_any`; guarded `generate_delta_files` against output symlinks; and added an
  explicit Zlib Adler-32 trailer bit-flip test (which also caught and fixed mapping `flate2`
  `ErrorKind::InvalidInput` to `DeltaError::CorruptPatch`).

## Verification

- `cargo fmt --check`: exit 0.
- `cargo clippy --locked -p goat2-host-kit -p goat2-host-service --all-targets -- -D warnings`:
  exit 0 (zero warnings).
- `cargo test --locked -p goat2-host-kit delta_ota`: 10 passed, 0 failed, 0 ignored.
- `cargo test --locked -p goat2-host-service update::delta_manifest`: 3 passed, 0 failed, 0 ignored.
- `cargo test --locked -p goat2-host-service update::pq::tests`: 9 passed, 0 failed, 0 ignored.
- `pnpm check:ratchets`: exit 0 (all ratchets passing; `crates/goat2-host/` `+0L`; zero new
  `[[package]]` crates in `Cargo.lock`; all touched Rust files < 1000 lines; zero production
  `.unwrap()`/`.expect(`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: exit 0 (`discipline: 0 finding(s)`).
- NOT RUN: full workspace Cargo sweep, cross-platform Windows/macOS live execution, and CI
  (focused local checks only per assignment).
