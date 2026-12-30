# Android Compose key collisions and the Wave 11F service leak

Lane 2 of the UI key collision audit (audited at `204e1710d3`, built on `ec24895d92`). Stage 1 pull request, Android only.

## Problem

Compose ends the app when two rows of one lazy list have the same key. Three screens took keys straight from the host: pull request
labels (a label named "notices" or "truncated", or one name twice), the worktree list (one path twice, two snapshots of one commit) and
file search (one path twice). Other lists used bare ids beside fixed keys. Separately, a static `WeakHashMap` held services that held
their own key, the client, so neither was ever collected.

## Decisions

- Producers remove duplicates, screens add a fixed prefix. Snapshots have no unique id, so their key carries the index.
- The registry holds live services weakly. The client's own frame listeners hold them, so they live exactly as long as the client.
- The last window's `close()` ends board work only: lookups, the board listener and the boards. The tab and emergency-stop listeners stay,
  because a connected host does not repeat the stop state and only the phone knows which tabs it closed. The first plan closed
  everything; the plan audit found that a reopened window would then not know that computer use was stopped.
- `RecentByKey` keeps the 256 values used last and finds older ones while a screen still holds them. A thread past that limit that no
  screen shows forgets which tabs this phone closed.
- GenUI rejects repeated node ids in one list, tab ids, column keys and option values. The codes are shared with the Rust, TypeScript
  and Swift validators: `duplicate_node_id`, `duplicate_tab_id`, `duplicate_column_key`, `duplicate_option_value`.
- `android-lazy-unprefixed-dynamic-key` is frozen at 0. It cannot see a bare value behind a prepared key (`row.key`), duplicates behind
  one prefix, or that a list only gets its fixed keys from an extension it calls.

## Proof

- Red on the base, green with the change: four list tests (`LazyListKeyCollisionTest`), client collection (`Beta26LiveViewTest`) and the
  GenUI codes (`GenUiContractTextVectorsTest`, which replays the contract's `unique_vectors.json`). The ratchet counted 23 findings on the base.
- The suites around the changed files fail in the same tests with and without the change: 44 in the first set and 137 in the wider set
  (some suites are in both). They need native bindings that the unit test build does not have, or failed before for other reasons.
- NOT RUN: emulator or device, the full Android test suite, release builds.

## Follow-ups

- `ios-duplicate-list-id` once the iOS lane has landed.
- `TurnThreadsStandIn.kt` copies the old thread mention rule that the web lane changes in Rust and TypeScript.
