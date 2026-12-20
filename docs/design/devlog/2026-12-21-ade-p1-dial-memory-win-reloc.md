# Devlog: Pen 2 DialMemory + 1s Idle Flow-Control Credit Return & Windows Content-Addressed Host Binary Relocation

- **Date:** 2026-12-21
- **Branch:** `feat/ade-pen2-dial-memory-and-win-content-reloc`
- **Base SHA:** `64ab4253c`
- **Work Class:** C4 (Core Pen 2 Transport Path-Selection & Flow-Control Contract + Windows Self-Update Binary Relocation Security Boundary)

## Summary

Implemented two disjoint P1 upgrades under strict clean-room rules and P→A→B→C→D discipline:

1. **Pen 2 `DialMemory` (24h Winning Candidate/Port Memory) + `1s` Idle Flow-Control Credit Return (Go `pen/` + Rust `crates/goat2-pen-net`)**
   - **`DialMemory`:** Added a bounded per-`(peer_id, network_fingerprint)` winning direct candidate/port cache (`DialMemoryTTL = 24h`, `DialMemoryMaxEntries = 1024`, `DialMemoryHeadStart = 25ms`, LRU eviction) with deterministic clock injection (`func() time.Time` in Go, `SharedClock` / `ManualClock` in Rust).
     - On direct dial candidate ordering, `OrderCandidates` deduplicates direct URLs and prioritizes the live remembered winner at index `0` without removing fallback candidates or injecting unadvertised addresses.
     - During path racing, non-remembered direct candidates give a live remembered winner a `25ms` head start and wake immediately if it fails.
     - Compare-and-evict (`EvictOnFailure`) removes stale entries immediately on uncancelled direct dial/handshake/confirmation failure or confirmed relay win (preserving entries on other network fingerprints and never evicting on caller/race cancellation). Network switches miss on fingerprint mismatch and support bulk eviction via `OnNetworkChange`.
   - **`1s` Idle Flow-Control Credit Return + Per-Frame Channel Separation:**
     - Added `CreditIdleFlush = 1s` (`STREAM_CREDIT_IDLE_FLUSH`) so unreturned consumed credit below `CreditEvery` (`64 KiB`) flushes after `1s` of receive-side idle on an injected deterministic timer/clock, eliminating sub-threshold sender stalls.
     - Separated outbound frames inside `stream.Splice` / `splice::splice` into a bounded outbound `DATA`/`FIN` queue (`cap = 4`) and a dedicated high-priority credit accumulator + wakeup signal driven by a single `outboundPump` / `outbound_pump`. Priority `TYPE_CREDIT` frames are always drained strictly ahead of queued `DATA`/`FIN` frames so stalled senders never starve behind outbound data backpressure.
     - Decrements `pending` inside the outbound pump immediately before `link.Send(TYPE_CREDIT)`, sets `sentFin` / `stopReader` around the actual `link.Send(TYPE_FIN)` transmission, ignores 0-byte `DATA` records without resetting or leaking the `1s` timer, and cleans up timers immediately on close/error.
   - **Conformance Parity:** Added `stream.CreditIdleFlush`, `pathrace.DialMemoryTTL`, `pathrace.DialMemoryMaxEntries`, and `pathrace.DialMemoryHeadStart` to `pen/conformance-vectors/host/net_test.go`, `net-constants.json`, and `crates/goat2-pen-net/src/limits.rs::TABLE`.

2. **Windows Content-Addressed Host Binary Relocation (`crates/goat2-host-service/src/update/`)**
   - Added `crates/goat2-host-service/src/update/relocation.rs` implementing immutable content-addressed staging at `<root>/<sanitized_version>/<bin>-<sha256[:16]>.exe` (default `<prefix>/relocated/`) alongside `<prefix>/versions/<version>/` (keeping `crates/goat2-host/` at `+0L`).
   - **Sanitization & Security:** Strictly rejects path separators, `..`, leading/trailing dots or spaces, NUL bytes, `:`, oversized components (`> 128` bytes), Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM0..9`, `LPT0..9` case-insensitive with or without extension), invalid SHA-256 digests, symlinks, and Windows reparse points (`FILE_ATTRIBUTE_REPARSE_POINT` + `O_NOFOLLOW` / `FILE_FLAG_OPEN_REPARSE_POINT`).
   - **Atomic Staging & Idempotency:** Stream-copies and SHA-256 hashes from verified source to an exclusive temp file (`create_new`), durably flushes and closes the handle before `rename_noreplace_durable` (`MoveFileExW(..., MOVEFILE_WRITE_THROUGH)` on Windows; `rename_noreplace` + `sync_parent_dir` on Unix), and succeeds idempotently when an identical verified target already exists without overwriting running binaries.
   - **Pointer Handoff & Bounded Pruning:** Atomically writes `<root>/.active-binary.json` strictly gated on actual activation (`activated == true`, never on `Ok(pending)`), renders hardened `.cmd` shims rejecting `cmd.exe` metacharacters (`%`, `!`, `"`, CRLF, `&`, `|`, `<`, `>`, `^`), and prunes generations beyond `KEEP_RELOCATED_GENERATIONS = 3` independently of Unix service definitions while preserving `current_exe()` (case-insensitive canonical comparison on Windows, stripping `\\?\` verbatim prefixes), failing closed on unreadable pointers, and ignoring OS-gated busy/access-denied errors (`5/32/33` on Windows, `EBUSY/ETXTBSY` on Unix).

## 4-Layer Vertical Wiring Table

| Layer | Item 1A: `DialMemory` | Item 1B: `1s` Idle Credit + Channel Separation | Item 2: Windows Content-Addressed Relocation |
|---|---|---|---|
| **1. Constants & Contracts** | `pen/internal/pathrace/dial_memory.go`, `crates/goat2-pen-net/src/limits.rs`, `pen/conformance-vectors/host/net_test.go`, `net-constants.json` | `pen/internal/stream/stream.go`, `crates/goat2-pen-net/src/limits.rs`, `pen/conformance-vectors/host/net_test.go`, `net-constants.json` | `crates/goat2-host-service/src/update/relocation.rs`, `crates/goat2-host-service/src/update.rs` |
| **2. Core State Machine / Policy** | `DialMemory` LRU + TTL + `OrderCandidates` (`dial_memory.go` / `dial_memory.rs`) | Dedicated priority `creditQueued` + `outboundPump` + `1s` idle flush (`stream.go` / `splice.rs`) | Sanitization, atomic temp+SHA-256+rename, `.active-binary.json` handoff, `prune_generations` (`relocation.rs`) |
| **3. Runtime Integration** | `pen/internal/pathrace/pathrace.go`, `crates/goat2-pen-net/src/pathrace/runtime.rs` | `SpliceWithOptions` (`stream.go`), `splice_with_clock` (`splice.rs`) | `crates/goat2-host-service/src/update/release.rs`, `crates/goat2-host-service/src/update/run.rs` |
| **4. Deterministic Verification** | `pen/internal/pathrace/dial_memory_test.go`, `crates/goat2-pen-net/tests/dial_memory.rs` | `pen/internal/stream/stream_credit_test.go`, `crates/goat2-pen-net/tests/stream_credit_idle.rs` | `crates/goat2-host-service/src/update/relocation_tests.rs` |

## A-Gate Review Refinements Applied

An independent `antigravity/gemini-4-neon` (high reasoning) A-Gate audit surfaced 12 P0/P1 hazards before build, all incorporated:
1. Guarded direct-failure eviction against race/caller cancellation and added compare-and-evict on confirmed relay wins when a remembered direct candidate was present.
2. Deduplicated `direct` before `OrderCandidates` / `len > 1`, guarded `rememberedFailed` single-close, skipped zero-duration `wait_any`, and aligned Go reset helpers + `limits.rs::TABLE` exact line citations.
3. Moved `sentFin` and `stopReader` into `outboundPump` around actual `link.Send(TYPE_FIN)`, copied frames in Go `sender()` to avoid buffer aliasing, and decremented `pending` inside `outboundPump` right before `link.Send(TYPE_CREDIT)`.
4. Sized Go `errc` to 4 with `failedCh` abort in `sender()`, enforced strict credit-first drain even under Go `select` randomness, and replaced `sync.Cond` in Go `writer()` with channel wake + `1s` timer ignoring 0-byte `DATA`.
5. Gated `.active-binary.json` handoff on actual `activated == true` (never `Ok(pending)`), decoupled `prune_relocated_versions` from Unix `service_definition_texts()`, passed verified `stage.host_binary_sha256` directly, enforced `FILE_ATTRIBUTE_REPARSE_POINT` + no-follow open + hardened `.cmd` shim quoting, and gated Windows lock error codes `5/32/33` strictly to Windows.

## C-Gate Review

(Pending Phase C completion.)

## Verification

(Pending final Phase C verification run.)
