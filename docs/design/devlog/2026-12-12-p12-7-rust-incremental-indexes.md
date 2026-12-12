# P12-7: incremental card indexes in Rust (goat2-client-core)

Lane: PRD Part 12 §2.1 #3, PABCD. Base: `origin/goat2` @ `deb64069d4` (P12-6 #5467 landed). Branch:
`feat/p12-7-rust-incremental-indexes`. Class: C2 (new pure crate module, no runtime wiring yet; parity-gated).

## Goal

Port P12-4's incremental child-card and launcher-owner indexes
(`packages/client-runtime/src/goat2/threadRegistry.ts`, #5461 `b335afffbd`) into layer-0 Rust in
`crates/goat2-client-core/src/indexes/`, plus separate follower indexes, with no runtime dependencies, and prove
TS === Rust with a shared golden fixture and a seeded differential test.

## Design

| file | holds |
|---|---|
| `indexes/card.rs` | `ChildCard` (flat subset of the wire `ThreadCard` the indexes read), `LaunchedBy`, `CardKey`, `childCardViewEqual` (`ChildCard::shows_same_row`), `isRunningChildCard`, `isRemoteDelegatedChild`, `launcherDependency` |
| `indexes/remote_id.rs` | exact `encodeURIComponent` / `decodeURIComponent` ports, `encode/decodeRemoteMachineThreadId`, `child_list_key` (`childListKey`), `childListKeyOf`, ECMAScript `trim` |
| `indexes/launcher.rs` | `LauncherOwners` (`makeLauncherOwnerIndex`: cardsByNode, localIds, remoteHolders, `ownerOf`), kept eagerly |
| `indexes/follows.rs` | followedByBot (bot -> host rows in order) and followersByThread ((environment id, thread id) -> bots) |
| `indexes/mod.rs` | `CardIndexes`: cardsByKey, parentsByChild, childrenByParent (members by arrival ordinal), nodeCardCounts, delegatedChildrenByLauncher, delegatedChildrenByEnv; record / remove / clear / environment id; child_cards; follow API; per-call told keys and `drain_notifications`; `select_child_cards` (port of `selectGoat2ChildCards`, the full-scan reference) |

Semantics carried over exactly (P12-4 devlog "Design" and "Decisions during build"): placement and canonical keys,
self-exclusion only for the owner machine's card with the launcher's id, arrival / update / removal / clear /
environment id transitions, a move tells old and new list, a staying card tells only on a row-view change (running
excerpt-only ticks silent), net-unchanged lists silent per call. JavaScript compares members by object identity; every
recorded Rust card gets a fresh instance revision and members compare by revision, which equals a client that decodes a
new object per recorded card.

Notifications: each call returns exactly the keys TypeScript tells (before listener filtering). The same keys collect
for `drain_notifications`, which leaves out a list that ends the frame (calls since the last drain) with the members it
started with. A consumer uses one of the two. Follow changes tell the bot and every thread whose rows of that bot
changed; card changes never tell follow keys and follow changes never tell child lists (`IndexNotifications` keeps
three fields).

## Decisions during build (2026-12-12)

- A gate, Grok 4.7 (PASS-WITH-FIXES). P1 "Option per field breaks view equality": already scalar-only
  (`fenced` as bool, `needsYou.kind`, `launchedBy.threadId`, `machine.nodeId`); silent-field vector added. P1 "told
  keys": the fixture now records every told list key in canonical form, observed over every key the vector's cards could
  be listed under, and Rust must tell exactly that set. P1 "owner add on update" and "host node id / clear": already as
  TS; a vector that updates a machine's card before its last removal was added after a mutation survived without it.
  P2: `.`/`_` node ids and `%2e` readers, the trim vector, a card with parent and launcher; follower rows kept whole
  and in order (two tasks may follow one thread), `unfollow` drops every task (the RPC names none), `forget_bot`.
- A gate, aside Opus advisor (no P0; port judged faithful on codec, trim, owner index, re-placement order, clear,
  environment id, duplicate keys, self-exclusion). P1 "wire mapping never exercised": the golden cards are now full wire
  `ThreadCard`s; `indexes_parity.rs` decodes each through `goat2_contracts::ThreadCard` (dev-dependency only, so the
  crate keeps zero runtime dependencies), checks the re-encoding equals the fixture JSON, and maps typed fields. That
  surfaced two wire facts: `launchedBy.kind` is `launch`/`promotion` only, and `launchedBy.threadId`/`environmentId`
  are `ProjectText` (trimmed, non-empty), so padded or blank launcher ids never reach a client; they stay in one
  vector flagged `offWire` to keep the trim logic equal. Machine node ids outside `[A-Za-z0-9][A-Za-z0-9._-]*` cannot
  reach a client either; their codec cases live in `indexes_remote_ids.rs` and in reader keys. P2s adopted: dead
  revision arm removed, frame-level net filter in the drain, a thread told on any change of its rows. P3s adopted:
  null-host seeded vector, forwarded own-host card, environment change across self-exclusion, TypeScript's normalized
  environment id recorded per step, reverse "told only if the row changed" property.
- Not adopted: mapping follow environment ids to card machines (no contract names that mapping; follows keep the
  gateway's ids), a caller-supplied instance id (a native client decodes every card, so a fresh revision per record is
  the TypeScript behaviour that client sees).
- The brief's `packages/client-runtime/src/state/threadRegistry.test.ts` does not exist; the registry and its tests are in
  `packages/client-runtime/src/goat2/`. The golden test is a new file there (`threadRegistryGolden.test.ts`) so it
  edits no existing test.

- C gate, Grok 4.7: PASS (one P3, a golden-test comment that contradicted the behaviour, fixed). C gate, aside Opus
  advisor: PASS, no P0/P1, no way found for the parity proof to pass while Rust differs. Fixed now: the drain contract
  is documented (the shell drains each frame; frame state lives until then; bots and followed threads are not
  net-filtered; `has_pending_notifications` is a "maybe"), and a follow updates every held row of that thread and task.
- Handed to P12-8 (UniFFI binding): ship one `ThreadCard -> ChildCard` mapping where the binding holds the contract
  types and have `indexes_parity.rs` call it (today the mapping lives in that test); expose owned signatures
  (`Option<String>`, owned cards for `select_child_cards`); decide whether `CardIndexes` sits inside `ClientCore` under
  one lock and one drain.

## Evidence

- `cargo test -p goat2-client-core`: all binaries pass (index binaries: batch 3, follows 3, parity 1 over 14 vectors and 541 steps, property 1 over 12 seeds x 400 steps, remote ids 4).
- Mutation check (each applied alone, then reverted): ECMAScript trim -> `str::trim`; running excerpt compared; `.`
  percent-encoded; self-exclusion removed; owner index told on update; per-call net filter removed; frame net filter
  removed; host node id ignored. Every one fails at least one index test binary.
- 12 child updates among 600 unrelated cards: 1 told key, 0 unrelated, exactly 12 placements; excerpt-only ticks: 0
  told; 3 bursts before one drain: 1 key.
- `threadRegistryGolden.test.ts` (vitest) regenerates the fixture byte for byte from `threadRegistry.ts`.
