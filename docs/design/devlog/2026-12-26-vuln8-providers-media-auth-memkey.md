# Security/DoS Hardening: OpenCode SSE, Claude Probe Drain, Media-Gen Decode Limits, WS Ticket/Revocation Durability, and Workspace Memory Key

## Goal
Close five verified Work Class C4 security and DoS defects on `origin/goat2` (`22a04d5533`) with red-first regression coverage, strict file-boundary isolation, zero static/discipline findings, and independent Phase A + Phase C security sign-off:
1. **VULN-8 P1-2:** Prevent OpenCode SSE `id:`/`event:` amplification and unbounded background `pump()` queueing from exhausting host memory.
2. **VULN-8 P1-3:** Prevent a hung Claude `initialize` control probe child from leaking FDs/processes and permanently wedging the per-home OAuth rotation lock.
3. **VULN-8 P1-7:** Prevent crafted pixel-bomb image payloads in `goat2-host-media-gen` from causing unchecked `image::load_from_memory` allocations.
4. **VULN-1 P2-1 & P2-2:** Prevent originless requests from burning origin-bound one-time WS tickets while preserving anti-probing burn on mismatched explicit origins, and fsync the parent directory after atomic temp-web revocation persistence.
5. **VULN-3 P1:** Prevent distinct workspaces with colliding basenames (or non-UTF-8 canonical targets) from collapsing onto the same `projects/local-*.md` memory page.

## Baseline & Audit Evidence
- **Baseline commit:** `22a04d553348217c7c8e07bb41a49cb74a3d6aae` (`origin/goat2`, 2026-12-26).
- **Phase P Research Leaves (observed now via 2 read-only leaves):**
  - Leaf 1: inspected [sse.rs](../../../crates/goat2-engine-opencode/src/runtime/sse.rs), [control.rs](../../../crates/goat2-engine-claude/src/probe/control.rs), [rotation.rs](../../../crates/goat2-engine-claude/src/probe/tests/rotation.rs), [imaging.rs](../../../crates/goat2-host-media-gen/src/imaging.rs), [library.rs](../../../crates/goat2-host-media-gen/src/library.rs), and [inline_image.rs](../../../crates/goat2-engine-sdk/src/inline_image.rs).
  - Leaf 2: inspected [ws_ticket.rs](../../../crates/goat2-host-kit/src/auth/ws_ticket.rs), [ws_ticket_tests.rs](../../../crates/goat2-host-kit/src/auth/ws_ticket_tests.rs), [durable_fs.rs](../../../crates/goat2-host-kit/src/durable_fs.rs), [temp_web_sessions.rs](../../../crates/goat2-host-mesh/src/temp_web_sessions.rs), [mcp.rs](../../../crates/goat2-host-memory/src/memory/mcp.rs), [mcp_ops.rs](../../../crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs), and [paths.rs](../../../crates/goat2-memory/src/paths.rs).
- **Phase A Independent Plan Audit (reported by independent Gemini Neon high auditor):**
  - Round 1: `REJECT_WITH_BLOCKERS` — caught (1) WS ticket Option A origin-probing oracle over GOAT's small origin allowlist, and (2) `derive_project_key` needing normalized-path basename extraction and Windows `\\?\UNC\` / drive-root handling; also recommended `durable_fs::write_file_atomic_with_mode` for `temp_web_sessions.rs`.
  - Round 2: `APPROVE` after adopting WS ticket Option B, normalized-path basename extraction, and `write_file_atomic_with_mode`.
- **Phase C Independent Code Review (reported by independent Codex Terra xhigh reviewer):**
  - Round 1 on `d7641f2fe6`: `CHANGES_REQUESTED` — caught (1) P1 unconditional `\` -> `/` replacement and whitespace trimming collapsing distinct Unix paths in `mcp.rs`, and (2) P1 count-only SSE `pump()` queue allowing 256 x 16 MiB (~4 GiB) queued payloads; plus P2 notes on `library.rs` `Rgba8` clone and missing `IDAT` in the crafted grayscale PNG bomb test.
  - Round 2 on `f6b5971381`: `CHANGES_REQUESTED` — caught (1) P1 `canonicalize(...).to_string_lossy()` collapsing distinct non-UTF-8 Unix canonical paths behind UTF-8 symlinks via `U+FFFD`.
  - Round 3 on `82c1933c35`: `APPROVE` (0 P0, 0 P1; boundary and secret-literal checks clean).

## Decisions
1. **OpenCode SSE caps & byte-bounded pump ([sse.rs](../../../crates/goat2-engine-opencode/src/runtime/sse.rs)):** Cap `id:` at `MAX_SSE_ID_BYTES = 4 KiB` (checked before the NUL guard) and `event:` at `MAX_SSE_EVENT_NAME_BYTES = 256 B` returning `HttpError::TooLarge`; store sticky `id` as `Option<Arc<str>>` to avoid per-event cloning; bound `SseStream::pump()` by both `PUMP_CHANNEL_CAPACITY = 256` events and `PUMP_MAX_QUEUED_BYTES = 32 MiB` via `tokio::sync::Semaphore` `OwnedSemaphorePermit` backpressure.
2. **Claude probe bounded drain & cleanup ([control.rs](../../../crates/goat2-engine-claude/src/probe/control.rs)):** Bound `InitPhase::Failed | InitPhase::TimedOut` drain (`io::copy` + `child.wait()`) with `CONTROL_DRAIN_TIMEOUT = 10s` (preserving existing rotation-exclusivity tests that advance 2s past `PROBE_TIMEOUT`), drop `reader` before cleanup, and bound `guard.cleanup()` with `CONTROL_CLEANUP_TIMEOUT = 2s` so the per-home OAuth rotation permit is always released.
3. **Media-gen bounded image decoding ([imaging.rs](../../../crates/goat2-host-media-gen/src/imaging.rs), [library.rs](../../../crates/goat2-host-media-gen/src/library.rs)):** Replace all 6 `image::load_from_memory` sites with `decode_image_bounded` using `ImageReader` + `image::Limits` (`max_image_width/height = 16_384`, `max_alloc = 128 MiB`) plus explicit `MAX_DECODE_PIXELS = 32 MiP` and `decoder.total_bytes() <= 128 MiB` checks to block 1-bpp-to-RGBA8 amplification; prefer `into_rgba8()` and `as_rgba8()` to avoid full-buffer clones.
4. **WS ticket Option B & durable revocation persistence ([ws_ticket.rs](../../../crates/goat2-host-kit/src/auth/ws_ticket.rs), [temp_web_sessions.rs](../../../crates/goat2-host-mesh/src/temp_web_sessions.rs)):** Validate syntax, expiry, and origin under a single mutex lock in `consume_for_origin_at`, preserving bound tickets when `presented_origin.is_none()` while burning on wrong/malformed `Some(...)` (anti-probing oracle) and evicting expired entries. Replace hand-rolled temp-file persistence in `persist_locked` with `goat2_host_kit::durable_fs::write_file_atomic_with_mode(path, &payload, 0o600)` (file sync, close, durable rename, Unix parent-dir fsync).
5. **Collision-resistant `derive_project_key` ([mcp.rs](../../../crates/goat2-host-memory/src/memory/mcp.rs)):** Preserve explicit `project_id` unchanged; for `cwd`-derived keys, preserve POSIX backslashes and path whitespace, restrict Windows prefix/separator normalization to Windows paths, hash lossless native canonical path bytes (`OsStrExt::as_bytes` on Unix, domain-separated UTF-16 on Windows) with SHA-256 (16 lowercase hex chars), and format as `local-<slug<=48>-<hash16>` (`<= 71` bytes, within `sanitize_slug`'s 128-byte cap, retaining `local-` unsynced semantics).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA (2026-12-26) |
|---|---|---|---|
| `goat/4a001dc4` | Security/DoS C4 lane | 5 fixes across 6 crates + devlog (delivered as verified patch) | `82c1933c35` (code tip before devlog commit) |

Ordered code commits on `origin/goat2` (`22a04d5533`):
- `894220eb65` — `fix(opencode): bound SSE id/event fields and pump channel capacity`
- `91a6392907` — `fix(claude): bound control probe drain and cleanup under rotation lock`
- `ecd428595c` — `fix(media-gen): enforce bounded image decoding limits against pixel bombs`
- `735600c045` — `fix(auth,mesh): prevent originless WS ticket burn and fsync revocation parent dir`
- `d7641f2fe6` — `fix(memory): hash normalized workspace cwd into local project keys`
- `b51968bc5d` — `fix(opencode): bound aggregate queued bytes in SSE pump with semaphore backpressure`
- `981a82c775` — `fix(memory): preserve POSIX backslashes and path whitespace in derive_project_key`
- `f6b5971381` — `fix(media-gen): avoid Rgba8 clone in thumbnail alpha check and add IDAT to bomb test`
- `82c1933c35` — `fix(memory): hash lossless native canonical path bytes in derive_project_key`

## Verification Proofs
All commands below were observed now on the exact code commits listed:
- **Red-first failures on unpatched `22a04d5533`:**
  - `cargo test -p goat2-engine-opencode --lib oversized_id_and_event_fields_are_rejected` -> FAILED (`sse.rs:372`).
  - `cargo test -p goat2-engine-claude --lib hung_control_child_releases_rotation_lock_after_drain_timeout` -> FAILED (`rotation.rs:195`).
  - `cargo test -p goat2-host-media-gen --lib imaging_rejects_oversized_dimension_and_pixel_bomb_images` -> FAILED (`tests.rs:501`).
  - `cargo test -p goat2-host-media-gen --lib thumbnail_rejects_oversized_dimension_image` -> FAILED (`library_tests.rs:307`).
  - `cargo test -p goat2-host-kit --lib originless_request_does_not_burn_origin_bound_ticket` -> FAILED (`ws_ticket_tests.rs:174`).
  - `cargo test -p goat2-host-memory --lib derive_project_key_disambiguates_colliding_cwd_basenames` -> FAILED (`mcp/tests.rs:930`).
- **Green verification on `f6b5971381` / `82c1933c35`:**
  - `cargo fmt --all -- --check` -> PASS (0 diffs).
  - `cargo test -p goat2-engine-opencode --lib runtime::sse` -> 7 passed, 0 failed (`f6b5971381`, unchanged in `82c1933c35`).
  - `cargo test -p goat2-engine-opencode --lib sse_pump_bounds_queue_and_delivers_all_events_in_order` -> 1 passed, 0 failed (`f6b5971381`, unchanged in `82c1933c35`).
  - `cargo test -p goat2-engine-opencode --lib pumped_streams_count_silence_from_raw_bytes_and_end_cleanly` -> 1 passed, 0 failed (`f6b5971381`, unchanged in `82c1933c35`).
  - `cargo test -p goat2-engine-claude --lib probe::tests::rotation` -> 5 passed, 0 failed (`f6b5971381`, unchanged in `82c1933c35`).
  - `cargo test -p goat2-host-media-gen --lib` -> 93 passed, 0 failed (`f6b5971381`, unchanged in `82c1933c35`).
  - `cargo test -p goat2-host-kit --lib auth::ws_ticket` -> 11 passed, 0 failed (`f6b5971381`, unchanged in `82c1933c35`).
  - `cargo test -p goat2-host-mesh --lib temp_web_sessions` -> 6 passed, 0 failed (`f6b5971381`, unchanged in `82c1933c35`).
  - `cargo test -p goat2-host-memory --lib memory::mcp::tests` -> 7 passed, 0 failed (`82c1933c35`).
  - `cargo clippy -p goat2-engine-opencode -p goat2-engine-claude -p goat2-host-media-gen -p goat2-host-kit -p goat2-host-mesh -p goat2-host-memory --all-targets -- -D warnings` -> PASS (`f6b5971381`), and `cargo clippy -p goat2-host-memory --all-targets -- -D warnings` -> PASS (`82c1933c35`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)` (`82c1933c35` and final devlog HEAD).
- `NOT RUN:` Full workspace `cargo test --workspace`; macOS and Windows native test/compile verification (cross-OS CI needed after patch application); `goat2-host` integration tests and unrelated crate suites; remote git push (restricted on this runner; delivered as verified `git format-patch` attachment).

## Open Gaps
1. **P2 — Legacy `projects/local-<basename>.md` migration (`mcp.rs`):** Existing workspaces that already wrote to `projects/local-<basename>.md` will now write new remembers to `projects/local-<slug>-<hash16>.md`. Follow-up: decide whether to add an explicit read-only legacy fallback or one-time owner-confirmed migration without reintroducing cross-workspace collisions.
2. **P2 — OpenCode SSE pump total-memory accounting & silence-timer interaction (`sse.rs`):** Byte permits currently bound queued events in the channel rather than parser `ready` deque/in-flight UTF-8 expansion, and backpressure pauses `chunk_within(silence)` while full. Follow-up: track parser+ready buffer bytes and consider decoupling silence-timer enforcement from consumer backpressure if needed.
3. **P2 — Media-gen aggregate peak decode concurrency (`imaging.rs`, `library.rs`):** `decode_image_bounded` bounds single-image decoder limits and RGBA8 pixel count (`32 MiP` / `128 MiB`), while internal decoder scratch memory and concurrent `thumbnail`/`verify_alpha` calls are not serialized by `COMPOSITE_SEMAPHORE`. Follow-up: evaluate extending semaphore gating or tighter `max_alloc` if concurrent thumbnail spikes are observed.
4. **P3 — Claude probe `fetch_usage`/`Cancelled`/`auth status` cleanup bounds (`control.rs`, `child.rs`):** Only the `InitPhase::Failed | InitPhase::TimedOut` drain path was bounded here; bounding `ProbeChildGuard::cleanup` / detached `auth status` workers is a clean follow-up.
