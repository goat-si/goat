# Lightweight Video Attachment Duration & Resolution Header Parser (Discussion #3940)

Base: `b443ffe6` (`origin/goat2`), branch `feat/video-attachment-metadata-parser-3940`.

## Summary

Implements [Discussion #3940](https://github.com/goat-si/goat/discussions/3940) so agents inspecting thread video attachments (MP4 / MOV / WebM / Matroska) receive container `durationMs`, `width`, and `height` through GOAT 2's existing attachment surfaces without adding any new crates, MPL/GPL dependencies, or redundant MCP tools:

1. **Contracts (`crates/goat2-contracts`, `packages/contracts-rs`, `crates/goat2-host-api`, `crates/goat2-host-mcp-catalog`)**:
   - Added optional `durationMs` (`safe_u64_opt`), `width` (`u32`), and `height` (`u32`) to `ChatAttachment` (`skip_serializing_if = "Option::is_none"`, `#[ts(optional)]`), matching GOAT 2's flat media metadata convention and keeping non-video wire payloads and legacy logs unchanged.
   - Blessed `packages/contracts-rs` via `GOAT2_CONTRACTS_BLESS=1` and verified `goat2-contracts --test generated`.
   - Accepted echoed optional `durationMs`/`width`/`height` on `McpAttachmentInput` and `thread.send_attachments` (`attachment.json`) while ignoring client-supplied values in `From<McpAttachmentInput> for ChatAttachment` so the host's sniffed upload record remains authoritative.

2. **Bounded Pure-Rust Header Parser (`crates/goat2-host-assets/src/assets/video_metadata.rs`, `video_metadata/{iso_bmff,ebml,tests}.rs`)**:
   - Zero new dependencies; zero `unwrap()`/`expect()` in production code; zero lines added to `goat2-host-core` (`host-core-src-lines` unchanged).
   - Enforces hard caps on total header bytes read (`MAX_VIDEO_HEADER_READ_BYTES = 512 KiB`), ISO BMFF boxes (`512`) and depth (`8`), EBML elements (`1024`), depth (`8`), and skipped `Cluster`s (`4`), plus dimension (`1..=65535`) and duration (`1..=100 years`) bounds.
   - **ISO BMFF (MP4 / MOV)**: walks top-level boxes and seeks past `mdat` without reading payload bytes (supporting trailing `moov` and 64-bit `size == 1` / EOF `size == 0` boxes); extracts `mvhd` v0/v1 (plus `mvex/mehd` and `mdhd` fallbacks) and primary `vide` track dimensions from `tkhd` (with 90°/270° rotation matrix swap) or `stsd` `VisualSampleEntry`; rejects image-only HEIC/HEIF/AVIF brands.
   - **EBML (WebM / Matroska)**: bounded VINT ID/size parser supporting unknown-size `Segment`, `Info` (`TimestampScale` + `Duration` f32/f64), and `Tracks`/`TrackEntry` (`TrackType == 1` -> `Video` `PixelWidth`/`PixelHeight`) with order-independent child handling.

3. **4-Layer Host & MCP Wiring (`crates/goat2-host-assets`, `crates/goat2-host-mcp-dispatch`)**:
   - `AttachmentUploads::publish_one` sniffs video metadata symlink-safely (`open_blob_no_follow`) outside the per-thread record lock, persisting `duration_ms`/`width`/`height` on `Upload` so `PUT` responses, `attachment.pending_list`, draft binding, and `resolve_for_send` -> `goat.jsonl` all carry host-verified metadata.
   - `AssetService::sniff_thread_blob_video_metadata` provides symlink-safe, traversal-checked header inspection for existing thread blobs.
   - `thread.read` (`mcp_thread_read`) filters `afterPosition`, `view`, and `runLimit` first, skips `view = "activity"`, and lazily enriches up to `16` distinct legacy/pre-existing video blobs per page with per-page path caching.

## Independent Neon C-Gate Review

One independent `Gemini Neon (High)` C-Gate review found 0 P0, 2 P1, and 2 P2 items—all resolved and re-verified:
- **P1 #1**: Allowed echoed optional `durationMs`/`width`/`height` on `McpAttachmentInput` and `attachment.json` so callers can forward the `PUT /api/attachments/upload/{token}` response directly into `thread.send_attachments` while keeping the host record authoritative.
- **P1 #2**: Moved `afterPosition`, `view`, and `runLimit` filtering before `enrich_video_attachment_metadata` in `thread.read` (and skipped `view = "activity"`) so discarded lines cannot waste I/O or starve the probe cap.
- **P2**: Clamped `u64` header lengths before casting to `usize`, added Matroska `Attachments`/`Chapters` segment-level IDs, fixed 3 `clippy::collapsible_match` warnings, and added unit + MCP integration tests for `size == 0` EOF boxes, 180°/270° matrices, `mehd` v1, live WebM, `Cluster`/element caps, forwarding `PUT` JSON into `thread.send_attachments`, and incremental `afterPosition` `thread.read`.

## Verification

- `GOAT2_CONTRACTS_BLESS=1 cargo test --locked -p goat2-contracts --test generated` & fresh `cargo test --locked -p goat2-contracts --test generated`: 7 passed, 0 failed.
- `cargo test --locked -p goat2-host-assets --lib video_metadata`: 11 passed, 0 failed.
- `cargo test --locked -p goat2-host --test mcp_attachments video_upload_exposes_duration_and_resolution_on_pending_list_and_thread_read`: 1 passed, 0 failed.
- `cargo test --locked -p goat2-host --test mcp_attachments an_upload_prepared_over_mcp_reaches_the_engine`: 1 passed, 0 failed.
- `cargo test --locked -p goat2-host-mcp --lib registry_schema`: verified catalog/Rust arg parity.
- `cargo fmt --check`: passed.
- `cargo clippy --locked -p goat2-contracts -p goat2-host-api -p goat2-host-assets -p goat2-host-mcp-catalog -p goat2-host-mcp-dispatch --all-targets -- -D warnings`: passed with 0 warnings.
- `pnpm check:ratchets`: passed (exit 0, zero regressions across 13,604 files; `rust-file-lines-over-1000` 134/134, `host-core-src-lines` unchanged).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: whole-workspace Rust tests, full-package test suites, frontend `pnpm test` / typecheck, and CI workflows (per focused local verification directive).
