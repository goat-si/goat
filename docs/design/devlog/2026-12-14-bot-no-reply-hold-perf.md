# Bot no-reply hold: bounded work on long streaming answers (goat2_perf_stream_reply_checks)

## Goal

`couldBeBotNoReplyPlaceholderPrefix` (`packages/goat2-client/src/botNotifyDedup.ts`) runs on every streamed delta of a
bot reply (`packages/client-runtime/src/state/threadDetail.ts` item compare, `packages/client-runtime/src/goat2/threadMethod.ts`
frame and log paths, `apps/web/src/app/BotChat.tsx` render). It must release an ordinary long answer after bounded work
on its start, with no change in what it holds.

## Baseline & audit

Baseline `origin/goat2` d236f43eac0 (2026-12-14). Per call on a text of n characters the hold did:

- `isBotNoReplyPlaceholder`: `trim`, an `isAscii` scan (all of an ASCII text), then on the whole text a
  `[...]+|[...]+$` wrapping `replace`, `[_-]` `replace`, `toLowerCase`, `split`, `filter` and `join`. The `[...]+$`
  alternative retries at every start inside a long interior run of wrapping characters, so a run of k such characters
  costs O(k^2).
- a private full `utf8ByteLength` scan of the whole text, only to compare it with 64 bytes.

So a streamed answer cost O(n) per delta and O(n^2) over the stream. The Rust twin
(`crates/goat2-host-kit/src/push/silence.rs` `could_be_no_reply_placeholder_prefix`) reads `buf.len()` in O(1); out of
scope here. GOAT 1 (`916b5ccc1b2`) has no no-reply hold to lift; the rule itself came from the GOAT 2 work in
`2026-12-12-bot-codex-no-response.md`.

## Decisions

- A code point outside the wrapping class `[\s()[\]<>*_"'.!…\-—–。]` always survives into the compared core
  (stripping, `_`/`-` to space, lowercasing and whitespace collapse never drop one; lowercasing maps one code point to
  one or more, never to whitespace). So a text with more such code points than the longest phrase has letters (17,
  computed from the phrase list) cannot be a phrase: `isBotNoReplyPlaceholder` stops counting at 18 and returns false.
  Texts within the budget (long whitespace, separator or wrapping runs around a phrase) still take the exact path.
- The exact `SILENT_EXACT` check runs only when the trimmed text is no longer than the longest marker (equal length is
  required for a match).
- Wrapping is stripped with a linear scan of one non-global character-class regex at each end, which removes the
  quadratic `[...]+$` case.
- The 64-byte gate uses the shared `packages/goat2-client/src/utf8.ts` `utf8ByteLength(text, stopAbove)` (same counts:
  lone surrogates 3 bytes, pairs 4), so it stops at the first code point that takes the count past 64 bytes (65-68).
- The `[SILENT] ...` check stays an anchored regex on the trimmed text; leading-whitespace trimming stays native.

## Verification

Head: see the READY report (branch `goat2_perf_stream_reply_checks`).

- Red first: `packages/goat2-client/src/botNotifyDedup.test.ts` "rejects a long answer after bounded work on its start"
  and "does the same work however long the answer grows" count per-character steps (`charCodeAt`, `RegExp.test`) and
  whole-text `toLowerCase`/`split`/`replace` calls through vitest spies restored after each measurement (no timing).
  On the baseline source both fail (5 whole-text operations; 1180000 steps for a 590000-character answer against 1180
  for 590 characters); with the change both pass.
- Parity: the shared Rust/TS vectors and new long cases (whole placeholders padded with thousands of spaces,
  `_-`, `*(`, `.`, U+3000, U+00A0 and `。`, Korean, `[SILENT] ...`; long English, Korean, emoji and backtick answers)
  pass. A scratch differential run (not shipped) compared the new functions with the baseline implementation on a
  seeded corpus of 20000 token strings, every prefix of 1500 more, and the long cases: zero disagreements.
- `npx vitest run src/botNotifyDedup.test.ts` in `packages/goat2-client`: 5 passed. `tsc --noEmit -p packages/goat2-client`:
  exit 0. oxlint on both files: exit 0. `pnpm check:ratchets`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`:
  see READY.

- `pnpm test` in `packages/client-runtime` (the threadDetail/threadMethod callers): 412 files, 4819 tests passed.
- Coordinator (independent): 73,520 differential inputs, zero changes; `createGoatBotTimelineHold` on Node 26.12.1, one
  Korean + emoji row, 2,048 updates of 16 UTF-16 units, median of 5 runs: 922.653 ms on the baseline, 3.879 ms with the
  change (cumulative logic only, no rendering); 40 client-runtime, 76 web, 7 mobile and 45 parity tests passed.

NOT RUN (by this lane): web and mobile suites (coordinator ran them), `lane=full` CI, the Rust twin (unchanged).
