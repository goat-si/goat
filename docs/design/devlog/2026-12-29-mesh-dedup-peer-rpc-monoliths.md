# Mesh Peer RPC Dedup & Monolith Splits

## Goal
1. Eliminate duplicated Pen/peer RPC handshake, `HelloCheck`/`read_hello`, `IdentityMismatch`/`VersionMismatch` refusal, capability check, WS text-frame loop, and `guard_peer_rpc` + `timeout_at` boilerplate across the four target peer RPC surfaces in `goat2-host-mesh` (`pen_links/mux.rs`, `pen_links/host_status.rs`, `pen_links/usage.rs`, `search/pen_peer.rs`) by unifying them in `crates/goat2-host-mesh/src/pen_links/peer_rpc.rs`.
2. Split `crates/goat2-host-mesh/src/phones.rs` (2,447 lines) into cohesive submodules under `crates/goat2-host-mesh/src/phones/`, each <= 1,000 lines, preserving all public/test APIs, owner-only persistence (`secrets::store`), and lock ordering.
3. Split `crates/goat2-mesh/src/cards.rs` (1,291 lines) into cohesive submodules under `crates/goat2-mesh/src/cards/`, each <= 1,000 lines, preserving all public/test APIs and re-exports.
4. Reduce `rust-file-lines-over-1000` ratchet count by 2 with 0 regressions and 0 P0/P1 findings from independent cross-model C4 review.

## Baseline & Audit Evidence
- Baseline commit: `51d05d16507594844e6505b38eb311d204bf5b93` (`origin/goat2`, 2026-12-29).
- Observed baseline line counts (`wc -l`):
  - `crates/goat2-host-mesh/src/phones.rs`: 2,447 lines
  - `crates/goat2-mesh/src/cards.rs`: 1,291 lines
  - `crates/goat2-host-mesh/src/pen_links.rs`: 966 lines
  - `crates/goat2-host-mesh/src/pen_links/mux.rs`: 590 lines
  - `crates/goat2-host-mesh/src/pen_links/host_status.rs`: 427 lines
  - `crates/goat2-host-mesh/src/pen_links/usage.rs`: 684 lines
  - `crates/goat2-host-mesh/src/search/pen_peer.rs`: 313 lines
- Post-refactor line counts (`wc -l`, observed on final commit):
  - `crates/goat2-host-mesh/src/phones.rs`: 348L + `phones/{admission:104, connection:431, invite:322, pairing:596, sign_key:148, store:261, types:364}.rs` (max 596L)
  - `crates/goat2-mesh/src/cards.rs`: 440L + `cards/{apply:332, replay:330, types:239}.rs` (max 440L)
  - `crates/goat2-host-mesh/src/pen_links/peer_rpc.rs`: 405L
  - `crates/goat2-host-mesh/src/pen_links/mux.rs`: 456L (-134L)
  - `crates/goat2-host-mesh/src/pen_links/host_status.rs`: 394L (-33L)
  - `crates/goat2-host-mesh/src/pen_links/usage.rs`: 570L (-114L)
  - `crates/goat2-host-mesh/src/search/pen_peer.rs`: 285L (-28L)
  - Duplicate check: `rg -n "HelloCheck|read_hello"` across `mux.rs`, `host_status.rs`, `usage.rs`, `search/pen_peer.rs` -> 0 matches.
- C4 security invariants preserved:
  - Incarnation binding: `admit_rpc_slot` runs `is_valid_rpc_incarnation` immediately after `gate.admit`; `fetch_one_shot_peer_json_admitted` runs `is_valid_rpc_incarnation` before dial AND after JSON payload decode; `read_rpc_hello` and `verify_rpc_payload_device` invoke `on_rpc_identity_refused` / `on_rpc_version_mismatch` before returning mismatch errors.
  - Owner-only persistence: `crates/goat2-host-mesh/src/phones/store.rs` retains verbatim `crate::secrets::store::{replace_file, set_mode, write_exclusive}` (`0o700` dir, `0o600` exclusive temp write, Windows scanner retry, `#[cfg(unix)]` dir `sync_all`).
  - Lock ordering: `Phones` keeps `list` -> `connected` ordering, never holds store locks across `.await` or `list_change` callbacks, and never acquires `list`/`connected` while holding `last_seen_persist`.

## Decisions
- **Peer RPC unification (`pen_links/peer_rpc.rs`)**: Centralized low-level WS dial + `HelloCheck`/`read_hello` + capability helpers + WS text-frame loop (`pub(crate)`) alongside `PenLinks` incarnation/fencing/admitted one-shot JSON RPC methods (`pub(super)`). `search/pen_peer.rs` reuses `open_peer_ws_hello`, `has_capability`, and `read_ws_text_frame` directly.
- **`phones.rs` decomposition**: Split into `phones.rs` + `phones/{types,store,connection,invite,pairing,sign_key,admission}.rs`. Kept all public APIs and `super::*` items intact for unmodified `phones_relays.rs`, `phones_room_revocations.rs`, and `phones_tests.rs`.
- **`cards.rs` decomposition**: Split into `cards.rs` + `cards/{types,replay,apply}.rs`. Kept all public APIs and `super::*` items intact for unmodified `cards_tests.rs`.
- **Cross-model C4 review (Round 1 on `ba2a1271`)**: Independent review by Codex `anthropic/claude-opus-5-6` (`high`) returned `APPROVE` with 0 P0/P1/P2 findings and 3 P3 suggestions. All 3 P3 items were addressed before finalizing: preserved original tungstenite error string in `PeerWsOpenError::HttpStatus`, fixed non-test rustdoc link `[super::types::INVITE_ENDS_KEPT]` in `phones/invite.rs`, and scoped devlog claims accurately.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/mesh-dedup-peer-rpc-and-monoliths` | mesh-dedup lane | `goat2-host-mesh`, `goat2-mesh`, devlog | `ba2a1271` (reviewed) -> amended with 3 P3 fixes (2026-12-29) |

## Verification Proofs
- `scripts/disk-preflight.sh` -> disk ok (244 GB free); dev-machine-check warns missing kache/libssl-dev on this VM (neither blocks `goat2-mesh`/`goat2-host-mesh`).
- `cargo fmt --all -- --check` -> exit 0.
- `python3 scripts/check-layers.py --manifests` -> exit 0 (`80 crates, 0 without a layer, 0 layer violations`).
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000`: 114 / 118, dropped by 2).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-mesh -p goat2-host-mesh -- -D warnings` -> exit 0 (0 warnings).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-mesh -p goat2-host-mesh` -> exit 0 (`goat2-host-mesh`: 516 passed, 0 failed, 1 ignored; `goat2-mesh`: 231 passed, 0 failed, 0 ignored; doc-tests 0/0). Note: untouched `crates/goat2-mesh/src/remote_tests.rs:575` (`events_go_out_in_change_order_across_a_detach_and_reattach`) exhibits a pre-existing thread-scheduling race on 2-vCPU VMs when `racer` calls `hub.detach("a")` before `old.apply` acquires the hub lock.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`0 finding(s)`).
- `.dSYM` count (`ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`) -> 0.
- `NOT RUN:` full workspace `cargo test --workspace` (scoped to `goat2-mesh` and `goat2-host-mesh`).

## Open Gaps
- Follow-up (outside this slice's write scope): `crates/goat2-host-mesh/src/pen_links/live_heads.rs:305-333` and `crates/goat2-host-mesh/src/pen_links/card_source.rs` still have their own `HelloCheck`/`read_hello` calls (note: migrating `live_heads.rs` to the shared one-shot helper will also enable identity/version refusal alerts on live-head pulls, which it does not currently fire).
- Stage 1 Batch/Train policy: push branch and open PR against `goat2` (or attach verified git bundle on HTTP 403) without merging.
