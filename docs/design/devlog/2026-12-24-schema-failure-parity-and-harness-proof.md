# Schema-failure parity, harness proof checks and ledger integrity (Wave 1, lane W1-L3)

## Goal

A run on the OpenCode or Pi engine handles Claude 5.6 the way the Claude engine does: an output that
cannot satisfy its schema fails with its own typed error, thinking titles work, and a model that
thinks without showing text does not look silent. A person also gets safer defaults around proof and
billing: evidence that hides a failed command is refused, a repeated invalid tool call is stopped,
tool markup inside untrusted output is inert, and an unpaid account is not retried. After a host
restart, a parent agent is told that its child's last step may already have run.

Outside this lane: the Claude, Codex, ACP and Muse engines, client apps, and any limit in
`scripts/ratchets.json`.

## Baseline & Audit Evidence

Baseline `e7168acd8a` (= `origin/goat2`), 2026-12-24.

- Observed: all ratchets pass. `host-core-src-lines` is 87,193 of 88,000. `rust-file-lines-over-1000` is
  118 of 118 and `rust-production-unwrap-expect` is 1,610 of 1,610, so neither may grow.
- Read: `goat2-engine-opencode/src/common/failures.rs:8-14` and `goat2-engine-sdk/src/pi/failure.rs` have no
  schema category. A step that finishes with `schema_enforcement_failed` ends the turn as done.
- Read: the host already counts any reasoning delta as model output
  (`goat2-host-core/src/core/actor/waits.rs:113-121`). Empty deltas are lost before it, in the OpenCode
  projections, the Pi translator and `EngineEventRedactor::push_delta_event`.
- Read: `DecisionPending` names no tool call, although the request's item carries one.
- Read: the usage ledger writes 14 event columns and has no notion of a refused attempt.
- Read: the engine crates are layer 0 and cannot depend on `goat2-host-kit` (layer 1).
- Read, published Pi package: Pi resolves request headers before it builds the payload, and a configured
  `anthropic-beta` header replaces Pi's own list. The payload's `betas` list is sent as that header.

## Decisions

1. D1 shared rules in `goat2-engine-api/src/lib/schema_failure.rs` (layer 0): `SCHEMA_ENFORCEMENT_FAILED`,
   `is_schema_enforcement_failure(stop_reason)`, `MAX_SCHEMA_RETRIES = 3`,
   `next_step(retries_used, partial_text) -> Retry | ContinueHint | GiveUp`, and an async
   `retry_schema_failures` bounded by the caller's deadline. `EngineError` gains `SchemaEnforcement { message }`.
2. D2 one-shot structured generation (OpenCode 1, OpenCode 2, Pi) retries at most 3 times inside its deadline. A live turn
   is never re-prompted automatically, because its tools may already have acted. It fails with class
   `validation_error`, code `schema_enforcement_failed` and `retryable: true`. With partial text on screen the message
   says to ask it to continue; without it, to send the message again.
3. D3 OpenCode detects the failure from the error name, type or message, and from the finish reason of the last
   step (`step-finish.reason`, `session.step.ended.finish`). A later step with another reason clears it. An
   interrupt stays an interrupt. HTTP 401, 402, 403 and 429 keep their own category.
4. D4 thinking titles: `goat2-engine-api/src/lib/thinking_beta.rs` holds the beta name and a merge that keeps
   existing values. OpenCode: `common/thinking_titles.rs` walks `provider`/`providers` -> models -> variants of the config content
   GOAT passes and sets the header on each model that asks for `display: "titles"`. Pi: the bridge extension appends to `betas` in
   `before_provider_request`. Unparseable config stays byte-identical.
5. D5 empty reasoning deltas pass through as an empty `ContentDelta(ReasoningText)`. The host counts them and
   draws nothing: `stream_delta` returns early on empty text (one line changed in place).
6. D6 `goat2-host-kit/src/harness/`: `receipt.rs`, `shell_exit.rs`, `tool_loop.rs`, `tool_markup.rs`, `usage_policy.rs`, `restart_note.rs`.
   - `verify_receipt`: digest over checks, no failed check, no masked exit status, same workspace, no other writer in a shared one.
     The parser is one pass: quotes, escapes, comments, here-documents, `[[ ]]`, substitutions, nested `sh -c` (depth 4).
     Masked: `||` followed by anything but a failing exit, a pipe without `pipefail`, a status dropped by `;`, a newline or `&`,
     and a leading `!`. Allowed: `rc=$?` later used by `exit $rc`, `exit ${PIPESTATUS[0]}`, and setup builtins such as `cd`.
     Wired: `review_findings.record` refuses command evidence with exit code 0 that is masked, and keeps the receipt with its
     verdict in the host's private review ledger. A shared workspace is recorded as unproven, not refused.
   - `ToolInputLoopDetector`: the third identical invalid input in a row is answered as blocked, and so is each further
     identical call, until the thread makes a different call. Wired in the MCP call entry, beside the circuit breaker.
   - `defuse_tool_markup`: breaks tool-call tags in untrusted text. In JSON it writes `<` as its `\\u003c` escape, so parsed
     values stay equal. Wired in `frame_untrusted_tool_output`.
   - `TerminalUsagePolicy`: billing and exhausted-quota failures get 0 retries, rate limits keep their budget. Wired in
     `ProviderWatch::on_retry`. OpenCode reports a billing retry as `ProviderRetry`, so the host can end it.
7. D7 `DecisionPending` gains optional `toolCallId` and `parentToolCallId`, filled from the request's item.
8. D8 ledger: `UsageEvent.accepted` (default true) and `credential_header_id` (default none). Refused rows are stored but
   count in no total. An accepted copy of the same key replaces a refused one. A row is refused when the log marks an
   error, or the run did not complete, and there is no output and no reported cost. The pin is a domain-separated SHA-256
   prefix over provider and account instance id, never over a secret. Columns are added in place without a schema version
   change, so an older host can still open the file.
9. D9 restart note: the child-summary text moves from `core/settle.rs` into `harness::restart_note::child_summary`. A child cut off by
   the restart gets the note first, so the byte limit cannot cut it. This removes about 12 lines from the host core.

Wiring needs small edits outside the lane's path list: `goat2-host-ports` (untrusted framing, provider wait),
`goat2-host-mcp` (call entry), `goat2-host-mcp-dispatch` (review record), and one-line edits in
`goat2-host-core` (`waits.rs`, `finish.rs`, `bot/decisions.rs`). The net line change of `goat2-host-core/src` stays at or below 0.

### Plan audit: round 1 GO-WITH-FIXES (9 blockers), round 2 GO-WITH-FIXES (0 blockers)

These amendments replace the matching parts of D1 to D9 above.

- **A1 (D3), real trigger.** OpenCode 1 does not forward unknown stop reasons: a schema failure usually arrives as finish reason
  `error`. The typed code is used only when the literal is present, in the error `code`, `type`, `name` or text, or in a step's
  `finish`, `reason` or `rawFinish`. `code` is read on its own, never hidden by `type`. An OpenCode 1 turn whose last own step
  ended with reason `error` fails as a general provider error instead of ending as done.
- **A2 (D3), last step decides.** The turn stores only the finish reason of its last own step (OpenCode 1: the message belongs to
  the turn's assistant; OpenCode 2: not while it takes over a background run). A new step or a stream recovery clears it. `Done` becomes `Failed`
  only at the final emission in `finish`, after the stop, steer, role and usage holds. A held outcome is never set to failed early.
- **A3 (D5), real deltas only.** An empty delta is sent only for an incoming reasoning delta event, never from a replay of stored
  parts. `goat2-engine-sdk/src/pi/events/redact.rs` and `event_redaction.rs` both pass it, tested with a non-empty secret list.
  Muse shares the second one and gets a regression test.
- **A4 (D2), one deadline.** Retries share one absolute deadline and stop when it has passed, never passing a zero timeout on.
  Every attempt finishes its cleanup before the next starts. The three classifiers return `SchemaEnforcement`. Pi's own
  retries count against the limit of 3. The title job stops on `SchemaEnforcement` as on `Refused` (same line of `title.rs`).
- **A5 (D8), refused rows.** A row is refused only when the log marks an error or an abort and it has no output, no reported
  cost, and either no tokens at all or an explicit 4xx status. Input tokens of an interrupted run stay billed. Refused rows without tokens are
  now stored by the Claude and OpenCode scanners. Runs recorded by the host itself are always accepted.
- **A6 (D8), fingerprints.** The stored rollup and snapshot fingerprints get an "accepted rows only" suffix, so each host version
  rebuilds after the other wrote. A row without tokens and cost never counts, even if an older host rewrote its flag. Tested
  new, old, new on one file.
- **A7 (D6), terminal billing.** Terminal means HTTP 402 or an exact billing or quota code, never matched text and never a 429
  without such a code. `session.step.failed` is not reported as a retry.
- **A8 (D6), markup.** The JSON escape is used only for the part that parses as JSON. The raw sections of a saved file use the
  visible replacement. Tested with a mixed file.
- **A9 (D6), loop detector.** Only `validate_decoding` and `validate_args` failures count. Both always run again, and "blocked" is
  answered only while they still fail. Any accepted call of the thread resets the count. A reset per run is not added: the grant does not name the run
  there, and a stale count can no longer block a valid call.
- **A10 (D6), parser verdicts.** Refused: `||` masking and a pipe without `pipefail`. Recorded as unproven: a status dropped by `;`,
  a newline or `&`, a leading `!`, and text that does not parse. The check runs after the replay lookup.
- **A11 (D6), message.** A terminal give-up shows the provider's cause and never claims a waiting time.
- **A12 (D7), ids.** `toolCallId` is filled only from a request item whose native reference names a tool call. OpenCode and Pi request
  items carry their own request id there today, so ids are read through an allow-list of driver and request kind. No id is guessed.
- **A13, from round 2.** Ids over `DECISION_ID_MAX_CHARS` are dropped. `parentToolCallId` is filled only where the driver names a parent
  tool call. The three hand-written ledger column lists, `rollup_resolved_keys` and the archive skip refused rows too, and existing
  databases get the columns through a guarded `ALTER TABLE`. Pi's own retry row carries the typed code. New code goes into new modules, because
  `v2/session/route.rs` and `actor/finish.rs` are close to 1,000 lines. The blocked answer of the loop detector keeps the
  current validation error. The ledger pin uses the provider instance id. GOAT never re-prompts a live turn; Pi may retry by itself.
- **A14, made while building (replaces D8's storage, A5's "stored by the scanners" and A6).** A refused row is not written to the
  `events` table at all. It stays with its log file's cursor (`FileCursor.refused`, the newest 200), so no total, rollup, archive or price
  can include it, and an older host cannot count it either. That makes the fingerprint suffix, the extra `accepted` column and the skips in the
  hand-written column lists unnecessary, and it closes the gap round 2 noted. An accepted copy of the same message removes the refused one.
  An older host that rewrites a cursor drops its refused list. Totals do not change.
- **A15, made while building.** The only new column is `events.credential_header_id`, added by a guarded `ALTER TABLE`. The pin is set for runs the host
  records itself. Scanned logs do not say which account they belong to, so their rows have none.

### Code review: round 1 FAIL (0 P0, 3 P1), on `1e57b80564`

Same model and effort as the plan audit, read-only, with the parser compiled alone and compared with `bash`.

- **P1, honest evidence refused** when a failure handler holds a pipe (`check || { grep x log | head; exit 1; }`).
- **P1, a masked check accepted** in an earlier list under `set -e`.
  Both had one cause: the judge read a flat list of tokens. It is now `shell_exit/judge.rs`, which follows groups, lists, pipelines and
  `set` the way the shell nests them. A fuzz run against `bash` (random commands with one failing check at a time) found four defects of the first rewrite, now fixed: `((` read as
  arithmetic, an `exit` that leaves only a subshell, `PIPESTATUS` after a group, and `set -e` inside a pipeline before `&&`.
  The fuzz script is not part of the repository.
- **P1, an invented `toolCallId`** for Claude prompts that no tool call asked for. An id now counts only when the request carries it as its own.
- **P2, all fixed.** The hint says to continue once the turn showed text or finished a tool. A schema failure named by the last step is kept
  when the execution's own error is generic, in live turns and one-shot generations. `eval` is followed, and a program that comes from a substitution is
  unproven. The OpenCode 1 error event and the recovery of a step have tests.
- **P2, kept on purpose.** `parentToolCallId` is part of the contract the lane was asked for. No allowed engine names a parent call yet, so it stays absent.
- **P3.** Fixed: evidence beside a harmless pipe or fallback, checks after a kept status, `pipefail` set after the pipe, the attempt number of a
  billing retry. Left: refused rows live in the cursor state, at most 200 per log file.

### Code review: round 2 FAIL (0 P0, 2 P1), on `1cab9f9b3a`

Round 1 was closed. The new judge refused two honest shapes, both fixed.

- **P1** `check || failed=1; ...; exit $failed` was refused as a mask. An assignment after `||` is now only a doubt.
- **P1** a tidy-up pipe after a kept status (`rc=$?; grep error log | head; exit $rc`) was refused. Pipelines, groups and lists of tidy-up commands
  now count as tidying up.
- **P2 and P3, fixed.** `exit &` no longer panics. `bash --norc -o pipefail` is read. The text of a `$( )` that is stored in a variable is a doubt. A later
  plain assignment replaces a saved status. Pi's `agent_error` knows earlier work. The one-shot case of a named step before a generic error has a test.
- The fuzz generator now also writes assignments, `set`, `cd` and `exit` in the middle of a command, which found five more contrived shapes,
  all fixed. About 2% of its `Masked` verdicts did not reproduce in `bash`. Those read so far were writes into a closed pipe, code that never
  runs and invalid arithmetic.

### Code review: confirmation PASS (0 P0, 0 P1), on `3bde8c2e95`

- Both P1s of round 2 are closed, and the merge is correct.
- **P2, fixed after the review:** `rc=$?; grep ok log && exit 0; exit $rc` was `Direct`. It is a doubt again.
- **P3, fixed after the review:** `grep x list | check` was refused as a mask. It is a doubt now.
- **Known limit.** The parser is not a shell. The reviewer's own generator found 38 `Direct` verdicts among 428 that `bash` does not support. All it read were
  contrived, mostly a check that never runs, such as `true || check; other`. No production code acts on a `Direct` verdict today: only a mask
  refuses evidence, and the verdict is stored in the host's private ledger. Anything that wants to rely on it has to close these shapes first.

### Code review: final check FAIL (0 P0, 1 P1), on `d30e576656`

A new reviewer read only the edits after `3bde8c2e95`.

- **P1, fixed.** The change for `grep x list | check` also refused `yes | cargo test`, whose status is the check's own. It is `Direct` again.
- **Fixed with it, older.** `find . -name '*.sh' | xargs shellcheck` and `git ls-files | xargs rustfmt --check` were refused. A `find` or `git` that lists files
  for `xargs` is now a doubt.
- **P3, fixed.** `cargo build; rc=$?; cargo test || exit 0; exit $rc` is refused again.
- **P3, kept.** `rc=$?; grep -q panicked log && exit 1; exit $rc` is a doubt, although that exit hides nothing. It is not refused.
- **P2 and P3, this entry.** The list of tested crates left out `goat2-host-core`, one test program was counted twice, and the discipline check was
  given for the wrong revision. Corrected below.
- Three of the four changed parser tests failed before the fix. The pipe test only gained cases that had to stay masks. 900,000 generated commands were read by the parser of
  `3bde8c2e95` and by this one. Nothing became newly refused and nothing became newly `Direct`.

### Code review: final check, round 2 PASS (0 P0, 0 P1, 0 P2), on `34cfa7407b`

- The reviewer's own 960,187 commands gave the same result against `3bde8c2e95`: nothing newly refused, nothing newly `Direct`.
- **P3, open.** The `find` and `git` rule looks only at the program name, so `git diff --exit-code | xargs echo` is a doubt and no longer a mask.
- **P3, open and older.** `rg -l x | xargs shellcheck`, `fd x | xargs shellcheck` and `gh api x | jq -e .ok` are still refused. `set -o pipefail` avoids it.

### Merge of `goat2` (`2dabcb1fe3`)

One conflict, in `core/settle.rs`. `goat2` had moved the child summary into `goat2-host-ports` (`lost_child_result`), so D9 now adds only the
restart note there (`restart_note::cut_off_summary`), and `settle.rs` is the same as on `goat2`.

### Order

1. Shared rules (D1, D4 merge), then host-kit primitives (D6) and contracts (D7).
2. Engines (D2-D5), ledger (D8), host wiring (D6, D9).
3. Generated contract files, devlog, checks.

### Acceptance and how each path is triggered

| Path | Trigger | Observed |
|---|---|---|
| schema failure, OpenCode 1 and 2 | step with that finish reason, then idle | failed turn, typed error item, both message forms |
| schema failure, Pi | `message_end` error naming it | typed error item |
| bounded retry | attempts that always fail, paused clock | 4 attempts in total, stops at the deadline |
| titles beta | config and payload with and without other betas | merged once, other values kept |
| empty thinking delta | empty delta on each engine | one empty delta reaches the host, nothing is drawn |
| receipt | masked, failed, edited, moved and shared cases | each named refusal |
| parser cost | 1 MB of nested operators | linear work count |
| loop detector | 3 identical invalid MCP calls, then another | blocked, then reset |
| markup | tags in text and JSON | inert, JSON values equal |
| billing retry | retry signal with a billing code | given up at the next check |
| ledger | refused then accepted copies, a database without the column, a restart | totals unchanged by refused rows |
| restart note | child active at restart | note in the parent's wake |

Checks: `cargo test` for each changed crate, `cargo clippy --all-targets -- -D warnings` for the same, `cargo fmt --check`,
`pnpm check:ratchets`, `pnpm check:parity`, `node scripts/check-discipline.ts`, `scripts/check-layers.py`, and contract code generation.

## Verification

Last code revision `34cfa7407b`, with `goat2` at `2dabcb1fe3` merged in. Only this entry changed after it. Cargo ran one job at a time on a 16 GB Linux host.

| Check | Code it ran on | Result |
|---|---|---|
| `cargo test` for the libraries of contracts, engine-api, engine-opencode, engine-sdk, host-kit, host-ports, host-engines, host-mcp, host-mcp-dispatch and host, and the integration tests `c521_decision_bounds`, `decision_tool_call`, `decision_approval_options`, `generated`, `core_behaviour`, `text_generation`, `pi_extension_titles_beta` | `9e97068aaf` | 17 test programs, 4,294 passed, 0 failed, 3 ignored |
| `cargo test --lib` again for engine-api, host-kit and host-mcp-dispatch | `34cfa7407b` | 1,400 passed, 0 failed, 1 ignored |
| `cargo test --lib` for host-core | `34cfa7407b` | 731 passed, 0 failed, 2 ignored |
| `cargo clippy --all-targets -- -D warnings` for host-core and the first nine crates above | `9e97068aaf` | pass |
| the same clippy again for engine-api, host-kit and host-mcp-dispatch | `34cfa7407b` | pass |
| `pnpm check:ratchets` | `34cfa7407b` | pass, no limit changed. `host-core-src-lines` 87,235 of 88,000, net -4 lines against `goat2` |
| `pnpm check:parity`, `node scripts/check-discipline.ts`, `scripts/check-layers.py --manifests`, `cargo fmt --check` | `34cfa7407b` | pass |
| contracts typecheck | `34cfa7407b` | pass |

Between the two code revisions only the shell parser with its tests and two engine-api tests changed.

Red before the change was recorded for the OpenCode, Pi, redactor, titles and one-shot tests. The ledger, host-kit and host wiring tests were written with their
code, so they have no red run.

- NOT RUN: `scripts/disk-preflight.sh` stops here because kache is missing. The owner approved scoped builds, and more than 120 GB stayed free.
- NOT RUN: `cargo test --workspace`, host-core integration tests, `goat2-host` integration tests other than `core_behaviour`, and clippy for `goat2-host` itself.
- NOT RUN: live OpenCode, Pi or Claude traffic. The wire shapes come from the published packages.
- NOT RUN: macOS and Windows. The packaged app and the web, desktop and native clients were not started. Of the client packages only the generated decision contract changed.
- NOT RUN: Fast CI. The push of the branch was refused (HTTP 403), so it is delivered as a bundle.
