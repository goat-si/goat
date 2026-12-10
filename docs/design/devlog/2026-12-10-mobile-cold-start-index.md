# 2026-12-10 · Mobile compact cold-start shell index (Part 9 Phase 0)

Closes Open Gap 1's phone half from [the wire audit](./2026-12-09-p9-phase0-wire-audit.md): a shell baseline past
512 KiB was dropped together with its cursor (`apps/mobile/src/connection/runtime.ts`), so every launch of an
account with hundreds of threads subscribed without a cursor and the host replayed every card.

## Change

- `apps/mobile/src/persistence/shell-cold-index.ts` (new, pure, Hermes-safe: JSON/Map/Set/Date.now only): the
  baseline is stored as a small header (`goat2:shell-index:<env>`: cursor, card count, per-chunk tokens, inbox) and
  chunks of 128 cards (`goat2:shell-index:<env>:<i>`). A chunk is columnar: one column per card field, with a
  dictionary when values repeat (engine, cwd, status, epoch, ...). Lossless against the JSON the legacy store kept;
  decoding is one native `JSON.parse` plus one assignment per field (repeated objects shared, cards are read-only).
- A chunk whose card objects are unchanged since the last write or read is neither encoded nor written again; the
  memo is dropped when the stored header differs (store reset, other writer).
- Cap 4 MiB of compact bytes (about 8,000 typical cards); past it baseline, cursor and index go together, as before.
- Read order: valid compact index, else the legacy `goat2:shell-baseline:<env>` string (older app versions), else
  null. The header starts with a 64-bit hash of itself and lists per chunk a token and a 64-bit identity digest
  (id, cardSeq, appliedSeq, machine node, field count per card). A truncated, missing, stale, foreign or
  identity-changed chunk (valid JSON or not) makes the whole index invalid and clears the writer's memo; nothing
  throws. The first compact save deletes the legacy key. A downgraded app finds no legacy key and does one full
  subscribe (its behaviour past 512 KiB today).
- Integrity trade-off: a full-content hash of every chunk cost about 24 ms per 650 KB under `node --jitless`
  (decode alone 3.6 ms), so free-text field contents are covered only as the legacy string was (JSON validity).
- Cards keep JSON equality; per-card key order can differ from the wire's (the shell compares cards by value).
- No wire, client-runtime, crates/, apps/web or apps/desktop change. Sending `subscribe_cards.options.known` stays open.

## Measurements (`apps/mobile/src/connection/shell-cold-start.test.ts`, Node/V8 under vitest)

| 1,200 realistic cards | legacy JSON | compact index |
|---|---|---|
| stored bytes | 1,732,776 | 663,886 (38%) |
| load, V8 with JIT (median, parse + checks) | 2.0-2.4 ms | 2.1-2.3 ms |
| load, `node --jitless` (interpreter proxy for Hermes) | 2.0 ms | 7.2 ms |

| 1,000 local cards, app killed, one card changed | before (base) | after |
|---|---|---|
| first subscribe after relaunch | `after: null`, 1,000 card frames, 1,452,553 B | `after: cursor`, 1 frame, 1,437 B |

The local load is not faster than the legacy parse would be (under an interpreter it is slower); the cold-start win
is that past 512 KiB a baseline now exists, so the first subscribe resumes instead of replaying every card. The
steady-state save after one card changes writes one chunk plus the header (was the whole string, every 2 s at most).
RED first: 6 of 7 new tests failed on base `97814a7b8c` (legacy not migrated, 1,200-card baseline dropped, cold
start `after: null` with 1,000 frames).

Review: gpt-6.1-terra xhigh round 1 REQUEST_CHANGES (P1 valid-JSON corruption accepted; P2 token collision across
writers; P2 inherited `__proto__` encoded). Fixed with the header hash and identity digest, random token part and
own-property encoding; tests for each corruption, two writers and `__proto__` added.

NOT RUN: load timing on a device under Hermes (Node/V8 and `node --jitless` only); iOS Simulator boot of this head
(no Xcode on the build Mac used).
