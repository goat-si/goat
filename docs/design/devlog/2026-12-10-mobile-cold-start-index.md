# 2026-12-10 · Mobile compact cold-start shell index (Part 9 Phase 0)

Closes Open Gap 1's phone half from [the wire audit](./2026-12-09-p9-phase0-wire-audit.md): a shell baseline past
512 KiB was dropped together with its cursor (`apps/mobile/src/connection/runtime.ts`), so every launch of an
account with hundreds of threads subscribed without a cursor and the host replayed every card.

## Change

- Tiered by size in `runtime.ts` `saveBaseline`: a baseline whose JSON fits 512 KiB stays the legacy single string
  `goat2:shell-baseline:<env>` (unchanged format, one native parse at launch). Past 512 KiB, where it used to be
  dropped, it goes to the compact index; crossing back removes the other format.
- `apps/mobile/src/persistence/shell-cold-index.ts` (new, pure, Hermes-safe: JSON, Map, Set, Math.imul,
  Math.random, Date.now): a header `goat2:shell-index:<env>` (16-hex hash of itself, cursor, card count, per-chunk
  token and 64-bit content hash, inbox) and chunks of 128 cards `goat2:shell-index:<env>:<i>`. A chunk is columnar:
  one column per card field, a dictionary when values repeat (engine, cwd, status, epoch, ...). Lossless against
  the JSON the legacy store kept (only own fields; per-card key order can differ, the shell compares by value).
- A chunk whose card objects are unchanged since the last write or read is neither encoded nor written again; the
  memo is dropped when the stored header differs and after any invalid read.
- Cap 4 MiB of compact bytes (about 8,000 typical cards); past it baseline, cursor and index go together.
- Read order: valid compact index, else the legacy string, else null. A truncated, missing, stale, foreign or
  changed chunk (any byte, valid JSON or not) makes the whole index invalid; nothing throws. A downgraded app reads
  the legacy key it understands; past 512 KiB it finds none and does one full subscribe (today's behaviour).
- No wire, client-runtime, crates/, apps/web or apps/desktop change. Sending `subscribe_cards.options.known` stays open.

## Measurements

From `apps/mobile/src/connection/shell-cold-start.test.ts` (vitest, V8) and the same module under `node --jitless`
(an interpreter proxy for Hermes), 1,200 realistic cards:

| | legacy JSON | compact index |
|---|---|---|
| stored bytes | 1,732,776 | 664,268 (38%) |
| load, V8 with JIT (median, parse + checks) | 2.0-2.4 ms | 2.0-2.3 ms |
| load, `node --jitless` | 2.2 ms | 20.7 ms (decode 3.6, hash ~12, rest checks) |

| 1,000 local cards, app killed, one card changed | before (base) | after |
|---|---|---|
| first subscribe after relaunch | `after: null`, 1,000 card frames, 1,452,553 B | `after: cursor`, 1 frame, 1,437 B |

The legacy column is what parsing that string would cost; base never kept it past 512 KiB, so the real comparison
for these accounts is the full replay. Under an interpreter the verified compact load is slower than a plain parse;
the content hash (required so a valid-JSON change cannot resume with a wrong card set) is why baselines under
512 KiB stay in the legacy format. The steady-state save after one card changes writes one chunk plus the header.

RED first: 6 of 7 new tests failed on base `97814a7b8c` (1,200-card baseline dropped, cold start `after: null`
with 1,000 frames). With the chunk hash check disabled, the valid-JSON corruption test fails.

## Review

gpt-6.1-terra xhigh. Round 1 REQUEST_CHANGES: P1 valid-JSON corruption accepted, P2 token collision across writers,
P2 inherited `__proto__` encoded. Round 2 REQUEST_CHANGES: P1 an identity-only digest still accepted value changes
(`unread`, `status`, `needsYou`). Closed after round 2 (two-round cap) with the full per-chunk content hash, the
size tiering, own-field encoding and random token part; tests cover id, unread, status, column, header, stale,
foreign-writer and `__proto__` cases.

NOT RUN: load timing on a device under Hermes (V8 and `node --jitless` only); iOS Simulator boot of this head (no
Xcode on the build Mac used); a third review round on the final fix.
