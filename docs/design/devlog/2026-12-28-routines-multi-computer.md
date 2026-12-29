# Routines on every connected computer (#7636)

## Goal
A person sees and manages the routines of any connected computer from one window. An empty list says which computer is empty and
leads to the ones that have routines. A computer that did not answer is never shown as having none.

## Baseline & Audit Evidence
Baseline `6fb06edf2873f2ae57e1abeab07f5c1a3479e655` (`goat2`), read 2026-12-28.

- Observed: the Routines page had no computer picker, and its empty state named no computer.
- Observed: the routine frames had no `machine` field, so a client could only ask its own host.
- Observed: `BotInspector.tsx` left Routines out for a bot on another computer.
- Observed: `schedule.run` had no `host`, while `schedule.list` and `schedule.update` did.

## Decisions
1. **One picker.** The page uses the Settings scope picker with its own words: All computers, or one. All computers groups the cards under
   a heading per computer and names the computer in each sidebar row.
2. **Unknown is not zero.** An offline computer, or one with an older GOAT 2, gets a line that says so and is not counted.
3. **Empty leads somewhere.** "No routines on Mac mini" is followed by one row per computer that has routines. A click switches to it.
4. **The owning computer runs the action.** Nine frames take an optional `machine`: list, create, update, delete, run, gate test, webhook
   delivery list, webhook test and replay. They go only to a peer that advertises `ui_remote_settings.routines/1`. Clients read the
   `remoteRoutines` host status flag. Without it the page works as before, for this computer only.
5. **Webhook secrets stay home.** Changing a webhook's address or signing secret stays on the computer that owns it. Replies to another
   computer carry no webhook address, and webhook or app event triggers cannot be made from there.
6. **A hidden text is not written back.** An update from another computer cannot replace a gate script or prompt with its redacted form.
7. **`schedule.run` with `host`** has its own capability, `remote_dispatch.schedule_run/1`, because older peers route the other schedule
   tools but would not know this one. The caller needs full access.
8. **Ids carry the computer.** Two computers can have the same task id, so the web client keys rows by computer and task.
9. **Schedule fields are unchanged.** Another lane adds a start time to the same form (#7657).

## Found while looking at the page
- The picker's styles were loaded only by the Settings sidebar, so the standalone page showed plain browser buttons. The picker now
  loads its own stylesheet.
- Computer names were cut off at the sidebar's edge. The row now fits, and the name gives way before the schedule does.

## Reviews
Independent review by Codex `gpt-6.1-terra` at xhigh, reading only.
- Round 1 on `093ce8224e`: FAIL, 0 P0, 1 P1. With an older home host the page showed this computer's routines although another computer
  was chosen, with live run and delete controls. Now the choice stays, the page says what to update, and nothing can be changed.
  Four P2 fixed with it: an empty list of all computers claimed too much, bots could hold up the routines, a drafted routine could find
  the wrong computer's main bot, and app event attempts were offered where they cannot be read.
- Round 2 on `1490d07122`: FAIL, 0 P0, 1 P1. A drafted routine moved to another computer when the chosen one went offline before it was
  saved. Now the draft keeps its computer, the form waits for another choice, and the store refuses a computer it does not have. One P2
  (exact counts although a computer had not answered) and one P3 (an old name in a link) fixed with it.
- Two rounds are the limit, so the fixes of round 2 (`32da809e77`) and the merge of `goat2` had no third review. The tests of the fixes were
  seen failing first.

## Verification Proofs
Run on Linux on `89268f056d`, which merges `goat2` at `1839be515f`. The commit after it changes only this entry.

| Check | Result |
|---|---|
| `cargo clippy --locked --all-targets` on the 13 affected crates, `-D warnings` | exit 0 |
| `cargo fmt --all --check`, `scripts/check-layers.py --manifests` | exit 0 |
| `cargo test --locked -p goat2-host --test remote_routines --test mcp_schedule --test admission --test tailnet_peers_ws` | 55 passed |
| `cargo test --locked -p goat2-host-ws --lib` | 837 passed, 1 ignored |
| `cargo test --locked -p goat2-host-mcp-dispatch -p goat2-host-mcp-catalog` | 963 passed, 1 ignored |
| `goat2-host-mcp` library tests | 611 passed, 1 ignored, see below |
| `cargo test --locked` on contracts, client-core, client-ffi, host-core, host-scheduler, host-cli, host-peer and host-ports | 5076 passed, 3 ignored |
| Affected web unit tests, 94 files | 930 passed, 2 skipped, see below |
| `pnpm -r typecheck` | exit 0 |
| `check:i18n`, `check:parity`, `check:ratchets`, `lint:oxlint`, `check-discipline`, `git diff --check` | exit 0 |

- Three `goat2-host-mcp` tests need `/tmp/x` to be missing, and the machine had an unrelated file of that name. They fail with it there
  and pass with an empty private `/tmp`, which is the number above. Not run on the base commit.
- One web file, `src/app/unknownIsNotNone.app.test.tsx`, ran out of its 10 seconds of setup while Rust was compiling. Its 10 tests passed when
  the file ran alone, and the number above counts them.
- Before the merge the client-ffi test `r18a_send_text_auto_routes_gsb1_when_negotiated_and_falls_back_to_utf8_text` failed once in a long
  run. It waits for any two messages and then looks for one of them. This change does not touch it, and it has passed in every run since.
- The page was looked at in Light and Dark with the demo host: all computers, the picker, an empty computer with its links, and an
  offline computer.

NOT RUN: two real computers over a live mesh (the host tests connect two hosts in one process).
NOT RUN: the full web, desktop and mobile suites, and the web browser tests.
NOT RUN: the full Rust workspace, macOS and Windows.

## Not in this change
- GOAT 1 had a run-now button on a bot's routines card. GOAT 2 did not have it before this change and still does not.
