# P12-7: incremental card indexes in Rust (goat2-client-core)

Lane: PRD Part 12 §2.1 #3, PABCD. Base: `origin/goat2` @ `deb64069d4` (P12-6 #5467 landed). Branch:
`feat/p12-7-rust-incremental-indexes`. Class: C2 (new pure crate module, no runtime wiring yet; parity-gated).

## Goal

Port P12-4's incremental child-card and launcher-owner indexes
(`packages/client-runtime/src/goat2/threadRegistry.ts`, #5461 `b335afffbd`) into layer-0 Rust in
`crates/goat2-client-core/src/indexes/`, plus separate follower indexes, with no runtime dependencies, and prove
TS === Rust with a shared golden fixture and a seeded differential test.

## Design (P)

Module `indexes/`:

| file | holds |
|---|---|
| `card.rs` | `ChildCard` (wire-shaped subset of `ThreadCard` the indexes read), `LaunchedBy`, `CardKey`, `childCardViewEqual`, `isRunningChildCard`, `isRemoteDelegatedChild`, ECMAScript `trim` |
| `remote_id.rs` | `encodeRemoteMachineThreadId` / `decodeRemoteMachineThreadId` (exact `encodeURIComponent` / `decodeURIComponent` ports), `childListKey`, `childListKeyOf` |
| `launcher.rs` | `LauncherOwners` (cardsByNode, localIds, remoteHolders; `ownerOf`), kept eagerly (equivalent to the lazy TS build: add/remove follow every map write) |
| `children.rs` | cardsByKey, cardOrder, parentsByChild, childrenByParent (ordered by arrival ordinal), nodeCardCounts, delegatedChildrenByLauncher, delegatedChildrenByEnv; place / placeAgain / placeLaunchesAgain; the per-call `ChildListChanges` (first-touch members, told only on net change); `select_child_cards` (port of `selectGoat2ChildCards`, the reference) |
| `follows.rs` | followedByBot (bot id -> ordered followed rows) and followersByThread ((environment id, thread id) -> bot ids) |
| `mod.rs` | `CardIndexes`: record_cards / remove_card / clear_cards / set_environment_id / child_cards; follow API; `drain_notifications` |

Semantics carried over exactly (P12-4 devlog "Design" and "Decisions during build"):
- Placement: `parent.threadId` set -> `childListKeyOf(node, parent)`; delegated (`parent` null,
  `launchedBy.via == delegate_task`, kind launch/absent, non-empty launcher id) -> owner (host without an environment id,
  else `ownerOf`); unknown owner -> listed nowhere; self-exclusion only for the owner machine's card with the launcher's id.
- Canonical keys: lookups and told keys decode and re-encode remote ids; a placement no lookup can produce is listed nowhere.
- Arrival: ordinal, owner index add, node count; place; re-place delegated cards under the card id and, on the node's first
  card, under the node id. Update: swap delegated index entries, place (moved -> both lists; staying -> member replaced,
  told only when the child-row view changed: running excerpt-only ticks are silent). Removal mirrors arrival. Clear: every
  non-empty list told, all indexes reset. Environment id change: new owner index, re-place every delegated card that names
  a launcher machine.
- Net-unchanged lists are silent: each call snapshots a list's members on first touch and tells only lists whose members
  differ at the end. JS compares card objects by identity; Rust gives every recorded card a fresh instance revision
  (`rev`) and compares those, so a card that leaves and rejoins in one batch with an equal but new object is told exactly
  as in TS.
- Wire mapping: each optional `ThreadCard` field the view compares has one empty form on the wire (`parent`,
  `archivedAt`, `needsYou` always present and nullable; `activeRunId`, `activeRunStartedAt`, `latestRunCompletedAt`,
  `latestRunOutcome`, `fenced`, `machine`, `launchedBy`, `via` absent or set; `openAsks` absent when 0), so `Option`
  reproduces the TS `===` results on host cards.
- Own-card listeners (`ownCardViewEqual`) stay in TS: out of this slice.

Notifications: every mutating call returns its `Told` (sorted, deduplicated child-list keys / bots / followed threads:
exactly the keys TS would tell, minus listener filtering) and also adds it to a pending set; `drain_notifications`
returns and clears the union (one UI frame). A batch of 12 child updates -> one parent key, zero unrelated keys.
Deterministic: `BTreeMap`/`BTreeSet` only, no clocks, no I/O.

Follower indexes (no TS registry counterpart; shaped on `ChannelFollowedThread` / `channel.listFollowedThreads`):
`replace_followed_threads(bot, rows)`, `follow_thread`, `unfollow_thread`, `forget_bot`; reads
`followed_by_bot`, `followers_of`. A bot is told when its row list changed; a thread when its follower set changed;
never a child-list key, and card changes never tell follow keys.

## Tests (RED first)

- `tests/fixtures/card-indexes.json` (`goat2-golden/1`, domain `card-indexes`): hand vectors (12-child batch, excerpt-only
  tick, environment-id move, canonical remote keys, self-exclusion, join-and-leave in one batch, clear) plus seeded random
  vectors; every step records the told keys and every candidate list as card instance numbers. Written and checked by
  `packages/client-runtime/src/goat2/threadRegistryGolden.test.ts` through `threadRegistry.ts`; replayed by
  `tests/indexes_parity.rs`.
- `tests/indexes_property.rs`: seeded differential (same generator shape as `threadRegistryChildIndex.test.ts`) against
  `select_child_cards`, told iff changed, index sizes equal to a fresh rebuild after every step.
- `tests/indexes_batch.rs`: 12-child batch -> 1 told key, 0 unrelated, placements counted; drain coalescing.
- `tests/indexes_follows.rs`: follower index transitions and separation.

## Gates

`cargo fmt --all --check`, `cargo test -p goat2-client-core`, `cargo clippy -p goat2-client-core --all-targets --no-deps -- -D warnings`,
`python3 scripts/check-layers.py`, `pnpm --filter @goat2/client-runtime test` (golden file), `pnpm check:ratchets`,
`node scripts/check-discipline.ts origin/goat2 HEAD`.
