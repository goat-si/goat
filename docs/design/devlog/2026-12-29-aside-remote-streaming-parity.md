# Aside: tool inputs, context size, mode changes, resumed folders and Guard text

## Goal
A chat over Aside Remote Control shows what each tool was called with and how full the context is. A mode change shows
at once and reaches Aside. A resumed chat keeps its extra folders. Guard says what it does over the local CLI, where nobody
is asked. All of it is in `crates/goat2-aside-acp`.

## Baseline & Audit Evidence
Base `1b816da634` (branch `feat/aside-acp-native-steer-parity`), read from code and then observed with failing tests.

- `src/remote_stream.rs:654` reported a drafted tool call with its name only.
- Token usage of messages was not read at all.
- `src/server.rs` (`handle_set_mode`) neither told Aside nor sent the options.
- `src/server.rs` (`handle_session_resume`) ignored `additionalDirectories`. `src/turn.rs` sent folders to a known session only
  when its model, effort, speed or mode had changed, so merging alone would not have reached Aside.
- `src/catalog.rs` said "Ask before" for Guard on both transports.
- `crates/goat2-engine-acp/src/items/projector/mod.rs:796`: the engine draws a running tool once, from the first report.

## Decisions
1. **A tool call is held until its input is whole** (`src/remote_tools.rs`): until something else follows, the message that has it is
   finished, or 500 ms passed without a change. Otherwise the running row would keep a half-written input. The first report is
   a `tool_call`, later ones are `tool_call_update`. Calls that no draft named are reported from their message.
2. **An approval shows a command only from a finished message.** The engine shows the recorded input as the full command and
   refuses an accept when it changed since. Before the message is finished the input is left out, and the card says that the full
   command is missing. The approval request replaces the input of the row, so the real one is sent again with the result.
3. **Only the context gauge goes out** (`src/remote_usage.rs`): `usage_update` with `used` and `size`. The engine would read a token
   breakdown summed over the turn as the context size and advise compaction too early. Usage of a turn end counts when the
   turn had at most one message and none with usage. A window Aside did not name is sent as 0, which the engine ignores.
   No cost, as its currency and scope are unknown.
4. **Options show and answer at once, then go to Aside** (`src/session_options.rs`). `session/set_config_option` does the same, since
   GOAT changes the mode through it. The next turn waits for the update, and a cancel ends that wait. The lock for updates is
   now one per session. An update without a confirmation is sent again with the next turn, also after a restart
   (`optionsUnconfirmed` in `sessions.json`).
5. **`committedDirs` in `sessions.json`** holds the folders the Aside session was told about. The next turn sends the new ones, over the
   CLI in front of the prompt. A record without the field counts as told about the folders it stored.
6. **Folders are merged on resume**, as the brief asks. ACP describes the list of a resume request as complete, so a folder the
   person removed from the chat stays with the session.
7. **Guard text follows the transport of the session**, which can differ from that of the catalog. After a fallback to the CLI the
   options are sent again.
8. Tests of `catalog.rs` moved to `catalog_tests.rs`, and the two option requests to `session_options.rs`, for the 1000 line limit.

## Active Branches/SHAs
| Branch | Scope | Base | Code tip |
|---|---|---|---|
| `feat/aside-remote-streaming-and-mode-parity` | `crates/goat2-aside-acp` | `1b816da634` | `9853e7fb63` (2026-12-28) |

## Review
All by `anthropic/claude-opus-5-6` in fresh subagents. A review by `gemini-4-neon` was asked for and did not run: the provider
refuses requests from subagents.

- Plan audit, two rounds: two High findings (inputs that change during an approval, a cancel that did not reach a waiting
  prompt), folded in before the code.
- Code round 1: one P1 (the mode change answered only after Aside, and the host takes a bridge without an answer for 10 s
  for a hanging one), four P2 and one P3, all fixed.
- Code round 2: approved, no P0 or P1. Its two P2 and one P3 were fixed after it in `9853e7fb63`, with tests. No third round
  looked at that commit.

## Verification Proofs (Linux)
- `cargo test --locked -p goat2-aside-acp`: 130 passed, 0 failed.
- `cargo clippy --locked --all-targets -p goat2-aside-acp -- -D warnings` and `cargo fmt --all -- --check`: exit 0.
- `node scripts/check-discipline.ts origin/feat/aside-acp-native-steer-parity HEAD`: 0 findings. `node scripts/check-ratchets.ts` and
  `python3 scripts/check-layers.py --manifests`: exit 0. `.dSYM` bundles: 0.
- `tests/remote_parity.rs` against the sources of the base: 16 of 18 fail. The other two guard what was right before.
- Seven protections were removed one at a time at `da9afaad59` (both cancel waits, the unconfirmed mark and its record, the cleared
  deadline, the withheld input, the push itself). A test failed for each.
- `tests/remote_parity.rs` 50 times with a busy loop on every core: 50 passed.
- `scripts/disk-preflight.sh` reported enough space and a machine without kache, so builds ran uncached.
- NOT RUN: a real Aside over Remote Control or the CLI, macOS, Windows, the whole workspace, any client.

## Open Gaps
- No live frame was seen. `arguments` and the usage names (`input`, `output`, `cacheRead`, `cacheWrite`, `totalTokens`) come from a public
  package with the same message format. Other usual names are read too. Next step: compare with one recorded turn.
- That Guard over the CLI denies without asking comes from the brief and was not observed.
- The usage ledger still gets no token counts for Aside. The engine first has to keep a turn's sum apart from the context size
  (`last_used_tokens` in `crates/goat2-engine-acp/src/engine/prompt_usage.rs`).
- A suspension that names another command than the tool call is refused by the engine without a question.
- When Aside refuses a mode change or cannot be reached, the client shows the new mode until the next turn sends it again, and that
  turn fails if Aside still does not take it. A cancelled update may still arrive at Aside late.
- After a fallback to the CLI the `modes` list of the session keeps its old descriptions, as ACP only updates the current mode.
  The `mode` option has the right one.
