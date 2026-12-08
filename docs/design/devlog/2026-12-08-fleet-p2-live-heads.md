# Fleet P2: live heads (Plane ① of the 3-plane fleet/card sync)

## Goal
Every machine's `running` and `needs_you` threads stay visible on Web, Desktop and Mobile across 60-1,000 busy
machines while the hub holds full card links to only about 8 of them, and token streaming on those threads causes
no fleet traffic. This slice delivers the pure-logic engine and the shared client reducer; host and app wiring is
the next slice (below).

## Baseline & Audit Evidence
Baseline `origin/goat2` 98a2b38791 (2026-12-08). All findings inferred from reading code and
`pen/protocol/CONTRACT.md` at that commit.

What Pen 2 offers to carry fleet data today:

- **Mesh records** (CONTRACT.md "Mesh", "Records", "Shared epoch"): Ed25519-signed JSON bodies of at most 2048 bytes,
  synced between members, saved in `mesh.json`, never deleted. Unknown `type`s are accepted as **opaque** records
  and forwarded, but every member can read their bodies (they are signed, not sealed), each one uses a slot of its
  signer's 144-record lineage share (kept by smallest hash, so new records can be dropped), and the whole set is
  capped at 4096. Unfit for live state that changes every 30 s.
- **View and snapshot watch** (CONTRACT.md "Ops", "Snapshot watch"): members, names, host keys, relays and an
  `online` flag from each member's last session. No per-member payload field, no pubsub, no KV store.
- **Service streams** (CONTRACT.md "Services", "Streams", "Relay"): a named stream (`goat2`) between two members'
  hosts inside a Noise session. "The relay sees only ciphertext": this is the only payload-blind channel, and the
  host already uses it for card links (`crates/goat2-mesh/src/link.rs`, `crates/goat2-mesh/src/pen/dial.rs`).
- Traffic counters, invites and code joins carry nothing usable.

## Decisions
- **Transport (shortest payload-blind path):** no Pen 2 or relay change. A machine sends a `LiveHeadPoke`
  (`nodeId`, `storeEpoch`, `digestSeq`, 32-byte `contentHash`; 159 B as JSON per machine in the 60-machine
  run) over the `goat2` service stream it already has to the hub (or that the hub's fleet feed opens briefly), on
  change and every 30 s. The hub pulls a `LiveHeadDigest` only when `LiveHeadDirectory::observe_poke` says the
  hash differs (a newer poke with the held hash only moves the held version up), and afterwards takes `LiveHeadDelta`s in order. Everything travels inside Noise sessions, so the relay
  stays blind. Opaque mesh records were rejected (readable by every member, capped, permanent).
- **Projection** (`crates/goat2-mesh/src/live_heads.rs`): a card is live when `status` is `needs_you` or
  `running`, or it has `activeRunId`; a fenced card is not live (clients show it stopped). `titleShort` keeps 48
  whole characters. `launchedByNodeId` is `launchedBy.environmentId` (the launching peer's Pen 2 node id, see
  2026-12-08-third-machine-launch-fold.md). `requestHash` is 8 bytes of SHA-256 over kind, summary and
  `needsYouAt`, so the request text never crosses this plane. `activityBucket30s` is
  `floor(updatedAt seconds / 30)`, so token streaming inside a bucket projects to an equal head and the tracker
  returns no delta.
- **Cap and ranking:** 64 heads per machine by default (256 accepted at most), `needs_you` first, then newest
  bucket, then thread id; the rest is counted in `overflow`.
- **Ordering:** `(storeEpoch: u64, digestSeq: u64)`. The owning host must raise `storeEpoch` on every restart (for
  example its start time in ms). A digest replaces only when newer; a delta applies only at `digestSeq + 1` in the
  same epoch, else `Gap` (pull a digest) or `Stale` (ignore). A delta or digest whose result does not hash to its
  `contentHash` is refused and changes nothing.
- **Hash:** SHA-256 over `goat2-live-heads/1\n`, `overflow` (u32 BE), then each head sorted by `threadId` as compact
  JSON with a u32 BE length prefix. The client treats it as an opaque 64-hex string (no crypto in
  `@goat2/client`); the hub verifies it.
- **Client** (`packages/goat2-client/src/liveHeads.ts`): same types, the same ordering rules, freshness (a machine
  not heard from in 90 s is shown stale, never dropped), and `selectLiveHeadRows`, which leaves out rows whose full
  card a linked stream already holds.

## Next slice (not in this branch)
Wire the tracker into the host's card publisher and the poke/digest frames into the `goat2` stream and the fleet
feed (`crates/goat2-host-mesh/src/pen_links/*`, `crates/goat2-host-ws/src/ws/feeds_fleet.rs`) and the frame
types into `crates/goat2-contracts`; those paths belong to the parallel lane FLEET-P0B-P1 and were not touched.
Until then nothing in the app calls this code.

## Verification (observed 2026-12-08 on this branch)
- `cargo test --locked -p goat2-mesh --lib live_heads -- --nocapture`: 10 passed (after review fixes). Fleet run: 60 machines,
  1,000 heads, 239,692 B of raw digest JSON (239 B/head), 9,540 B of pokes; 0 digest changes over 1,000
  token updates; 60/60 busy machines visible with 0 card links; 60 pulls once, then none.
- `pnpm exec vitest run` in `packages/goat2-client`: 14 files, 98 tests passed (after review fixes); the fleet run measured
  239,896 B raw and 20,566 B gzipped (its synthetic titles come from a 12-word vocabulary, so real titles compress
  less; the ~60 KB estimate stands for real text).
- `cargo clippy --locked -p goat2-mesh --lib --tests -- -D warnings`, `cargo fmt --check`,
  `pnpm run typecheck` (`@goat2/client`): clean.


## Review (round 1, Codex gpt-6.1-terra xhigh, on 68d4b87057)
- P1 fixed: a newer poke carrying the held hash (restart with the same heads, or A -> B -> A missed) left the
  receiver on its old version, so the next delta read as a gap. `LiveHeadDirectory::observe_poke` (Rust) and
  `liveHeadsNeedPull` (TS) now move the held `(storeEpoch, digestSeq)` up to the poke's; tests cover both cases.
- P2 fixed: a delta is bounded before it is applied (each list at most 256 entries, ids at most 256 bytes, no
  thread named twice across both lists); test covers refusal without state change.
- Reviewer confirmed the Pen 2 transport conclusion. No round 2 (no P0/P1 remains).

NOT RUN: full workspace `cargo test`, repo-wide `pnpm -r typecheck`, GOAT 1 comparison (no v1 equivalent of a
cross-machine live-heads plane found; the reviewer had no pinned `origin/dev`).
