# Stage 4 Bilingual Transport Migration — Mobile Pen Client (Go → Rust)

## Goal
Deliver Phase 4A (shared deterministic Go ↔ Rust Golden Protocol Conformance Vectors in `pen/conformance-vectors/`, verified identically by both `go test` and `cargo test`) and Phase 4B (mobile-only Rust Pen client transport inside `goat2-mobile-transport` + sync-only UniFFI facade in `crates/goat2-client-ffi/src/pen_transport_ffi.rs` with native binary/Z1 WebSocket pass-through, gated behind a dedicated temporary experimental rollout switch `mobile.penTransport: "go" | "rust"` with default `"go"`, 2-crash auto-rollback, and localized Settings toggle across all 9 mobile locale catalogs).

## Baseline & Audit Evidence
- Baseline commit: `f9f9aaaad904edd0e6a557cadf46bc2fb2727ed6` (`origin/goat2`, 2026-12-14).
- Observed now:
  - `scripts/disk-preflight.sh` → `ok, 321 GB free`, `dev-machine-check: ok, kache 2.4.0`.
  - `cd pen && go test ./internal/ident ./internal/wire ./internal/stream ./internal/session ./internal/login ./internal/pathrace` → all 6 packages PASS (`0.014s`–`1.057s`).
  - Existing crate layers (`scripts/check-layers.py`): `goat2-mobile-transport` is Layer 0, `goat2-client-ffi` is Layer 1 (Layer 1 → Layer 0 dependency is valid).
  - `apps/mobile/modules/goat-pen-rs/scripts/link-state.test.ts:103` enforces `FINGERPRINT_CRATES` matches `crates/goat2-client-ffi` workspace path dependencies.
  - `crates/goat2-client-ffi/tests/bindgen.rs:122-155` enforces zero async UniFFI exports (`!swift.contains(" async ")`, `!kotlin.contains("suspend fun")`).
  - `apps/mobile/modules/goat-pen/go/socket.go:458-461` (`RecvText`) refuses non-SchemaBinary binary frames; coordinator confirmed Rust mobile Pen transport must natively pass through binary/Z1 frames with a clean hook for Stage 1's `zstd_bridge.rs` (zero edits to `zstd_bridge.rs` in Stage 4).
  - Commit `55fd0165b8` (`#6015`) graduated and retired Part 12 flags (`goat.mobile.part12.v1`); Stage 4 creates a dedicated, self-contained `goat.mobile.pen_transport.v1` switch without restoring any retired Part 12 flags.

## Decisions
1. **Docs-first specification:** `docs/design/2026-12-14-stage4-bilingual-pen-transport.md` written before code and audited by Gate D-1 (`codex / gpt-6.3-astra`, `high`/`default`, `role: "review"`).
2. **Vetted Rust crypto crates (no hand-rolled curve/lattice math):** Add `x25519-dalek` 2.0.1 (`static_secrets`, `zeroize`), `blake2` 0.10.6, and `ml-kem` 0.3.8 (`zeroize`) to `crates/goat2-mobile-transport/Cargo.toml` alongside existing `Cargo.lock` crates (`ring`, `sha2`, `hmac`, `base64`, `data-encoding`, `zeroize`, `tokio-tungstenite`), recorded in `docs/structure/40_deps.md`.
3. **Single-library sync-only FFI:** `crates/goat2-client-ffi/src/pen_transport_ffi.rs` keeps a 2-line footprint in `lib.rs`, runs `tokio` strictly on an internal worker runtime, catches panics with `catch_unwind`, rejects poisoned mutexes, and invokes `PenSocketListener` callbacks with zero Rust locks held.
4. **Native binary/Z1 pass-through:** `PenClientSocket` and `PenSocketListener::on_binary_frame` pass binary/Z1 frames through natively with a pluggable `InboundBinaryProcessor` trait seam for Stage 1 post-merge integration.
5. **Safe rollout switch:** `mobile.penTransport` defaults to `"go"`, persists in SQLite hot-shell KV (`goat.mobile.pen_transport.v1`), freezes once per launch, auto-rolls back after 2 consecutive unconfirmed crashes, and surfaces in `Settings → About GOAT 2 → Experimental` across all 9 mobile locales.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/244a6077` | Stage 4 bilingual transport lane | Phase 4A Golden Vectors + Phase 4B Rust mobile Pen FFI + experimental rollout switch | `f9f9aaaad904edd0e6a557cadf46bc2fb2727ed6` (base, 2026-12-14) |

## Initial verification before code review
- Gate D-1 Design Audit (`thr_308fcc71b6c11117f86c11707ae12e80`, `codex / gpt-6.3-astra` `high`/`default`): Round 3 **PASS** (0 P0, 0 P1) on `docs/design/2026-12-14-stage4-bilingual-pen-transport.md` Rev 3 (SHA-256 `b43f13bcd09d59d75fd0a60a54be6dda2c5e835a4a563a7be306135c36859ac4`).
- Phase 4A Go Golden Vectors & full `pen/` suite: `(cd pen && go test ./...)` → PASS (all packages including `conformance-vectors`, `internal/session`, `internal/daemon`, `internal/relay`, `internal/relayserver`, `mobile`).
- Phase 4A + 4B Rust tests & Clippy:
  - `cargo test --locked -p goat2-mobile-transport -p goat2-client-ffi` → PASS (88/88 tests: 5 Golden Conformance Vector suites `01..05`, 4 live Rust-initiator ↔ Go-responder interop tests, 6 `pen_transport_ffi` tests, deterministic Swift+Kotlin `bindgen` with zero async/suspend exports, 19 `raw_ingress`, 11 `conversation_cache`, 10 `engine_contract`, 5 `snapshot_replay`, 4 `card_indexes`, 4 `quic_loopback`, 15 unit tests).
  - `cargo clippy --locked -p goat2-mobile-transport -p goat2-client-ffi --all-targets -- -D warnings` → PASS (0 warnings, 0 errors).
  - `python3 scripts/check-layers.py --manifests` → `ok, 65 crates, 0 without a layer, 0 layer violations`.
- Phase 4B Mobile tests & Repo gates:
  - `pnpm --filter @goat/mobile test --maxWorkers=6` on 9 suites (`penTransportSwitch`, `penTransportBridge`, `penSocket.transportSwitch`, `penSocket`, `platform`, `ExperimentalTransportSection`, `catalogs`, `link-state`, `startupModuleGraph`) → PASS (125/125 tests).
  - `pnpm --filter @goat/mobile typecheck` → PASS (0 errors).
  - `pnpm lint:oxlint` → PASS (0 warnings, 0 errors across 12,487 files).
  - `pnpm check:ratchets` → PASS (all ratchets pass; `rust-production-unwrap-expect` lowered to 1942/1943, `os-side-effect-apis` 0/0, `mobile-unsafe-dynamic-imports` 1/1).
  - `pnpm check:i18n` → PASS (9 locales, 0 missing keys, 0 problems).

## Phase C recovery

The first audit of `9425fd4fb274f1c6e1c03b9be8db8886f4f28bb9` found a false revocation path and connection-ordering defects. The repair at `aa33d600b9e79701bcc037aa98bbf55bdaedc655` separated authenticated refusal reasons from close text and retained early events. A second review found three remaining blockers. All three reproduced before the fixes in `0a657cc30035fa6381e3d40f413dcd7959e1162c`.

- A relay session never populated the direct cache. The loopback Go fixture in `pen/internal/interoptest/main.go` now serves an authenticated addrs record. The FFI test opens via relay, reconnects with only the learned address and rejects another cache-only open after unpair. It passed 50 consecutive runs with four Rust test threads and load on all cores. The bounded in-memory cache checks the pre-open epoch, key and age. OS discovery remains live and supplies hints at dial time. A relay-free pairing stays relay-free.
- The DNS fixture accepted a mismatched question, type, class and owner, a truncated answer and an error on the other family. All six now fail closed. A matching truncated response retries via TCP. The IPv6 loopback test previously failed name lookup and now connects to the literal address.
- Dropping a link and timing out an inner upgrade both left a socket alive. The client now owns both outer tasks and scopes the candidate tasks to their race. Peer-side closure, stalled confirmation cancellation and timeout, and terminal error priority have regression coverage.
- The app invalidates Go and Rust caches on unpair and reset. Pending opens count toward the machine cap with one racer slot. Background-only activations start the health window on foreground promotion. The native build fingerprint includes both relay lists.
- `cargo fmt --check`, `cargo test --locked -p goat2-mobile-transport -p goat2-client-ffi` (101 passed), Clippy with all targets and warnings denied, and `node scripts/check-discipline.ts f9f9aaa HEAD` passed on the repair contents. The 16 selected mobile suites passed 195 tests with one macOS-only skip. React Compiler reported zero bailouts on the ten changed production files. Typecheck, oxlint and the repository i18n check passed. The mobile catalog suite checked nine locales.
- The OS side-effect ratchet flagged both ephemeral UDP client bind choices. The inventory now records the bounded, connected client sockets under `scripts/lib/os-side-effect-allowlist.ts`. The repository ceiling stays at zero.

## Open verification at commit time

The final-head gate results and both independent code verdicts belong in the handoff so the reviewed SHA remains unchanged. The release freeze prohibits merging, CI labels and screenshot waivers.

NOT RUN: Release Hermes iOS simulator, native Swift/Kotlin builds and Android device verification on this Linux lane. The simulator lane must verify the exact head and upload the populated screen before merge.

## Integration and full mobile check

- The review of `254a5b1c4bf4f9449a723501ae5891cc90054d77` identified two additional route-cache mismatches. Tests reproduced both lost hints. The repair in `4e2e0f1805` limits eviction to raced candidates and keeps existing allowlisted relay hints with their original age when the same node returns only addresses.
- `0624c951f5906ad45e1bf3538c5d339846e78d36` incorporated `76835563cc73535077eeeb9a3f817a721eb5e103` after the Stage 1 landing. Both dependencies, the Kotlin imports, the relay lists and the dictionary stayed in the build. The Stage 1 codec and its exports match the base. The first auditor confirmed these changes and closure of all previous findings. The uncached Go suite passed, Rust passed 110 tests including the shared bridge, and 303 targeted mobile tests passed with one Darwin-only skip.
- The full mobile run then found six APK harness failures from the missing React Native switch and one freeze guard failure. Added the switch to the existing mock and reviewed the 15 synchronous calls on each platform. The 21 affected APK, freeze and queue tests passed. The guard continues to reject any unlisted entry.
- A live Go echo test reproduced a rejected PCM frame on the speech route. The FFI now recognizes the same speech prefix as the Go bridge and restricts outgoing raw frames to even, nonempty PCM16 chunks up to 16 KiB. Both native shells check the encoded size before decoding. Speech in the app continues to use Go.

## PR 6027 Apple prelink recovery

The device build of `676ecf1b916a680a3c4592d0e171cd13265fb281` reported flags zero on the prelinked object. At that head `cargo tree --locked -p goat2-client-ffi --target aarch64-apple-ios -i ring` found direct Pen crypto, Quinn and rustls/WebPKI. The simulator graph agreed. The FFI lockfile closure at `76835563cc73535077eeeb9a3f817a721eb5e103` contained neither Quinn nor ring.

The 100 ARM64 LSE archive members come from Rust's compiler-builtins. The [pinned compiler source](https://github.com/rust-lang/rust/blob/59807616e1fa2540724bfbac14d7976d7e4a3860/library/compiler-builtins/compiler-builtins/build.rs#L623-L675) generates 25 instruction and size combinations in four memory orderings. The installed ARM64 compiler-builtins archive also contained 100 of these members. Cargo's package tree cannot identify which archive members Apple's linker actually pulled. The fix leaves the compiler runtime, assembly flags and `verify_prelinked` unchanged.

The FFI opts out of the standalone QUIC feature and selects Apple system TLS for WSS. CocoaPods and the static host smoke links declare Security and CoreFoundation. Pen records and identities use the same RustCrypto implementation across platforms. The original dependency check failed on ring and Quinn. After the change `bash apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh` passed for both iOS targets and the Apple silicon host. The five golden suites, six Go interop tests, four QUIC cases and positive and negative WSS checks passed locally. The WSS cases used rustls on Linux.

NOT RUN: Apple device and simulator prelink, Apple TLS runtime, Swift smoke, Release Hermes and screenshot verification. The Mac build lane must verify the new head.
