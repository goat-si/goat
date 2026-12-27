# Bot Live tells the person when the delegated Codex turn fails (#7453)

## Goal

In a Live call over the ChatGPT sign-in (Codex), the voice hands work to a Codex turn. When that turn cannot reach its
model, is refused, hits a limit or fails, the call shows it and says it, and stays open.

## Baseline & Audit Evidence

Baseline `929b8d5042` (2026-12-27). Read in code at that commit:

- `crates/goat2-engine-codex/src/realtime.rs`, the event pump in `start_inner`: only `Notification::Realtime` was
  forwarded. `Notification::Error` and `Notification::TurnCompleted` for the call's thread fell into `_ => {}`.
- `CodexRealtimeBridge::append_speech` existed with a test and no production caller.
- Live v2 clients are strict. The web validator refuses an unknown status field (`apps/web/src/voice/liveVoiceV2.ts`
  `STATUS_KEYS`), and the iOS and Android decoders drop a frame with an unknown code. Android and iOS show nothing for a
  recoverable `error` frame. All three draw `work` cards with the host's own title.

Observed with codex-cli 0.180.0 (`codex app-server`, scratch `CODEX_HOME`, local fake endpoints, 2026-12-27):

| Endpoint | Frames for the turn |
|---|---|
| nothing listening | `error` with `willRetry: true`, `responseStreamDisconnected`, status `null`, repeated. No `turn/completed` within 45 s |
| HTTP 401 | five retries with status 401, a final `error`, then `turn/completed` `failed` |
| HTTP 429 `usage_limit_reached` | no retry, a final `error` `usageLimitExceeded`, then `turn/completed` `failed` |
| HTTP 500 | five retries with status `null`, a final `error` `internalServerError`, then `turn/completed` `failed` |

These turns were started by text, as in the issue. Error text can contain the endpoint's address.

## Decisions

- **A work card, not a new status code.** One card per turn (`codex-turn:<turn id>`): running while Codex retries, then
  failed, succeeded or cancelled. Shipped clients already draw it, it is in the resync snapshot, and no contract changes.
  The recoverable `provider_error` notice the issue suggests names the voice service, not Codex, gives no reason, and phones
  do not show it.
- **Spoken through `append_speech`.** Trouble is spoken: the first retry of a turn and its failure. Later retries, a recovery
  and an interruption are silent. If Codex refuses the notice, the card is still there and the host logs a warning.
- **The reason is one of four** (connection, sign-in, usage limit, other). Codex's own text does not enter the call.
- **The host writes the words** in the language the call was started in (nine web languages, else English), like other job titles.
- **A final `error` alone is ignored.** The turn's completion carries it, as in the engine's own handling.
- **Live v1** (web kill switch) has only an error event that ends the call, so the words join its transcript.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/bot-live-surface-codex-turn-failures` | engine pump, Live v1 and v2 host | see the branch head |

## Verification Proofs

- Before the fix, `cargo test -p goat2-host-speech --lib v2_turns_tests`: 5 failed of 5. Each failure mode timed out waiting
  for a frame, which is the reported silence. The v1 test was written after the fix.
- After the fix: 7 passed, and 30 of 30 repeat runs of the first six with `RUST_TEST_THREADS=4`.
- `cargo test -p goat2-engine-codex -p goat2-host-speech`, `cargo clippy` on both with `--all-targets -- -D warnings`,
  `cargo fmt --all --check`, `scripts/check-layers.py --manifests`, `check-ratchets` and `check-discipline`: green.
- The real Live panel and pill rendered in Chromium, Light and Dark, from `work` frames of this shape that went through
  `decodeLiveV2ServerFrame`. The render test was scratch and is not in the tree. No web, iOS or Android file changed.
- Independent review (`gpt-6.1-terra`, xhigh) of `9e0010fd1f`: no P0 or P1. Its P2 (a second retrying turn hid the first one's
  completion) got a test that failed first and a set of turns instead of one. Two translations were corrected.
- Clippy was red on macOS at the baseline: `main_files` in `home_layout/databases.rs` has only a Windows caller (#7579).
  A separate commit marks it `#[cfg(windows)]`.

## Open Gaps

- NOT RUN: iOS and Android builds or a phone call. Their decoders and card views were read, not run.
- NOT RUN: a Windows build of the `#[cfg(windows)]` commit.
- The minimized web pill anchors a long line at its end, so it can clip the first letters of these titles.
- NOT RUN: a spoken call against OpenAI's voice service. Whether the voice reads the notice aloud at once while it waits for the
  turn is up to Codex.
- A retrying card settles when the turn completes, so it can still say "Retrying" while a recovered turn finishes its work.
- The issue's optional "still waiting" notice for a turn that sends nothing at all is not built.
