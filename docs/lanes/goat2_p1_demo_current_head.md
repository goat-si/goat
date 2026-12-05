# Part 1 Linux replay, 2026-12-05

**7 of 7 Linux host conditions passed** at `399e1e31740219625f156eec266c22946cf2ca7f`. The recorded-engine replay exited 0 after 42 s on Linux x86_64 with four available CPUs. The previous full replay also passed 7/7 at `ff1bbbf897eb` (+53.5 ms, one clean log, six after crash). The earlier baseline at `64f9025ecf96` passed 3 of 7. The packaged Mac run is still open.

| Condition | Full Linux replay |
|---|---|
| 1. Card-list startup and crash settlement | **PASS.** Median host spawn to first cards frame was 121.2 ms at 10 threads and 185.7 ms at 1,000. Median paired increase **+71.7 ms** (limit +100). Maximum distinct hot logs through catch-up were **1 and 1** (large-set limit 50). All five crash copies showed all 1,000 fixture IDs, settled the five target IDs as interrupted, and read at most **6** logs (limit 55). |
| 2. Engine lanes and run cap | **PASS.** Two running and one queued for 500 ms at cap two. All three completed. |
| 3. Input during a run | **PASS.** A person-thread steer reached the active turn. The bot card showed `followup`. The requested follow-up reached the steering-capable engine as an accepted steer in one completed run. An explicitly queued non-bot follow-up started run two. Both runs completed. All three fake sessions consumed their expected exchanges. |
| 4. MCP child start and parent wake | **PASS.** The registered main bot started one worker. Its exact result reached the main bot’s second turn, which answered. Both first-turn briefs passed their role and authored-text checks. |
| 5. Host crash and restart | **PASS.** The worker was interrupted. It had one run and 5 engine requests before and after restart. No extra session appeared in 1.5 s. The parent received the exact restart wake. |
| 6. Card-index rebuild | **PASS.** Removing the index rebuilt it from the registered bot and worker folders. Two cards before and after, zero differences. |
| 7. Stored bytes per turn | **PASS.** GOAT 1 grew by 180,224 and 200,704 B (median 190,464 B). GOAT 2 grew by 6,501 and 4,181 B (median 5,341 B). Ratio **35.7×**. |

### Startup evidence

The seven paired increases in ms were +205.7, +170.6, +47.6, +66.8, +71.7, +58.3, +71.7. A separate run of condition 1 passed at +73.2 ms. An intermediate run during other work measured +125.6 ms with the correct log counts, so the time margin depends on load.

The 1,000-thread regression counter went from 1,000 distinct verified slots to zero during snapshot projection. An independent Linux probe with **no cards subscriber** still read 1,001 hot logs before the fix. Stack samples at verifications 66, 201 and 901 all reached `try_settle_thread` from the startup auto-settlement sweep. It entered the write path to check newly created idle threads whose inactivity deadline was still in the future. The fixed sweep checks the index and linked PRs first, then rechecks candidates under the write locks. Plan mode now uses the supplied snapshot card. Unknown historical unread marks refresh after the snapshot. A cursorless reconnect gets missed same-sequence refreshes. [Counter test](../../crates/goat2-host-core/src/core/snapshot_reads_tests.rs) · [Settlement sweep](../../crates/goat2-host-core/src/thread_actions/timers.rs)

### Bot delivery and first-turn prompts

The card’s `followUpMode=followup` and the bot’s effective `steer` are a separate product discrepancy. The explicit bot steering policy landed in `7a785fcaf0`. The replay waits for the card, requests its displayed mode, and records the accepted input, delivery, and engine exchange. The non-bot case independently exercises queuing. [Bot policy](../../crates/goat2-host-core/src/bot/mod.rs)

The old C4 fixture created a bot-kind thread apart from the registered main bot session. For the recording `Respond with the following text: fixture simple ok`, the diagnostic run captured the following first-turn inputs.

```text
[Quick message: if this conversation already answers it, reply now with one goat_send_to_user {kind: "result"} and no other tool calls.]

Respond with the following text: fixture simple ok
```

```text
[GOAT: the agent in GOAT thread "thr_ab281bbb3dc04788878cdfcd2bc36600" sent this message, not the user.]

Respond with the following text: fixture simple ok
```

C4 and C5 now configure the recorded model on the registered main bot session. Generated `evidence/c4.json` and `evidence/c5.json` contain the bare recording, both actual initial prompts, and the engine wake. The main brief preserves the six ordered sections and exact current message. The worker brief preserves the exact delegated task, identifies both threads, and includes notes, reporting, and personal-data rules. GOAT 1 at `916b5ccc1b2` also put the current message last and introduced worker instructions with the task. GOAT 2 uses its own tool names and thread IDs. [GOAT 1 main brief, lines 40–95](https://github.com/goat-si/goat/blob/916b5ccc1b2/apps/server/src/channels/channelBotSessionBrief.ts#L40-L95) · [GOAT 1 worker brief, lines 67–184](https://github.com/goat-si/goat/blob/916b5ccc1b2/apps/server/src/channels/channelWorkerBrief.ts#L67-L184)

To reproduce from the tested checkout, export GOAT 1 at the pin and install its dependencies as in the baseline commands below. With `s` pointing to your lane’s private scratch directory containing that `v1` export, run:

```sh
scripts/disk-preflight.sh && scripts/part1-demo.sh \
  --v1-root "$s/v1" --out "$s/replay" --work "$s/replay-work"
```

The command writes the verdict to `$s/replay/RESULT.md` and the seven evidence files to `$s/replay/evidence/`.

## Baseline at `64f9025ecf96`

**3 of 7 host replay conditions passed** at `64f9025ecf96a1638e6739a630389e25266fca2e`, the fetched `origin/goat2` at run start. The full demo exited **1** after **164 s** on Linux x86_64 (4 available CPUs). The four failures reproduced individually. The packaged Mac result remains open.

The run used the real debug host with the Codex driver, a fake app-server replaying recorded exchanges, and fresh data homes. The table follows the numbered PRD conditions. MCP coverage beyond child start and the hot-log measurement appear separately below.

## Commands and results

From the tested checkout, with Bash and a fresh lane scratch directory:

```bash
s="$HOME/.cache/goat2/scratch/goat2_p1_demo_current_head"
mkdir -p "$s/v1"
set -o pipefail
git -C ~/Developer/goat archive 916b5ccc1b2 | tar -xf - -C "$s/v1"
scripts/disk-preflight.sh && (cd "$s/v1" && pnpm install --frozen-lockfile)
scripts/disk-preflight.sh && scripts/part1-demo.sh --v1-root "$s/v1" \
  --out "$s/full" --work "$s/work" --keep-work
```

The full command writes a verdict and `full/evidence/cN.json` for each condition, then returns one aggregate exit code. For the four failures, the independent command was `target/debug/goat2-parity-part1-demo --only "$n" --work "$s/diagnostic-$n"` with the indicated condition number.

| PRD condition | Command / exit | Verdict and measurements from the full run |
|---|---|---|
| 1. Card-list startup | Full / 1; only 1 / 1 | **FAIL.** Across seven alternating clean restart pairs, median spawn to first cards frame was 192.4 ms at 10 threads and 645.1 ms at 1,000. Median paired increase was 459.2 ms (limit 100). Maximum distinct logs read through card catch-up was 11 and 1,001 respectively (large-set limit 50). After a crash with five open runs, all five restarts read 1,001 logs (limit 55). |
| 2. Engine lanes and global run cap | Full / 1 | **PASS.** With three sends and cap two, the card stream showed two running and one queued for 500 ms. Peak running was two. All three completed. |
| 3. Follow-up during a run | Full / 1; only 3 / 1 | **FAIL.** The human steer was accepted in one run. The bot persisted a follow-up default, but the demo sent its second input as a steer. Its delivery outcome was unknown and only one run finished. The demo timed out waiting for two. |
| 4. MCP child start and parent wake | Full / 1; only 4 / 1 | **FAIL.** One MCP child start succeeded. The worker completed, and its exact summary reached the parent’s second engine turn, which answered. Two initial turn/start prompt mismatches failed the strict replay. |
| 5. Host crash and restart | Full / 1; only 5 / 1 | **FAIL.** SIGKILL interrupted the worker. It had one run, five engine requests before and five after the kill, and no extra engine session in the 1.5 s observation window. The resumed parent received the exact restart wake. Two initial turn/start prompt mismatches failed the strict replay. |
| 6. Thread folders and card index | Full / 1 | **PASS.** Removed the scratch index after shutdown. On restart the store reported a complete rebuild from three folders because the index was missing. Three cards before, three after, zero differences. |
| 7. Stored bytes per turn | Full / 1 | **PASS.** GOAT 1 grew by 180,224 and 200,704 B (median 190,464 B). GOAT 2 grew by 6,501 and 4,186 B (median 5,343.5 B). GOAT 1 used 35.6× as many counted bytes per turn. |

Condition 7 uses logical lengths. GOAT 1 counts the checkpointed SQLite database and WAL in the v1 persistence replay. GOAT 2 counts the thread’s `goat.jsonl` and `card.json`. Those files measured 4,749 + 1,752 B after turn one and 8,929 + 1,758 B after turn two. Turn one includes thread creation.

## Baseline failures and initial diagnoses

- **Startup.** The isolated rerun still read 1,001 logs and exceeded the time limit (+248.1 ms). In the full run, the clean store-open counter was zero at both sizes. The atime probe also covers the initial subscription. Each snapshot card passes through `serve_card`, which can look the thread up again for Plan mode and apply the unread overlay. First access to an unverified store slot verifies its log tail. These paths explain how list serving can open logs beyond the 50-thread dedupe pass. The timing does not attribute cost to individual paths. See [snapshot loop](../../crates/goat2-host-ws/src/ws/mod.rs), [serve_card](../../crates/goat2-host-core/src/core/commands.rs), [attention overlay](../../crates/goat2-host-core/src/bot/attention.rs), and [ensure_ready](../../crates/goat2-thread-store/src/store.rs).
- **Crash settlement within condition 1.** The harness counts created cards by title prefix. All five crash restarts returned 1,001 cards and settled five runs. Direct inspection found an interrupted finish for **each of the five target IDs in all five copies**. Only 995 titles retained the fixture prefix. This made the aggregate settlement assertion false. A repair can match fixture IDs across restart. The independent log-read and startup-time failures remain. See [measure_start and c1](../../crates/goat2-parity/src/part1_demo.rs).
- **Bot follow-up.** The persisted bot card says `followup`. The harness reads the asynchronous card cache immediately after `run.accepted` and selects steer for any value other than `followup`, including a missing card. The fake recorded an unrecorded `turn/steer`. The cache value at the decision was not captured. A focused repair should synchronize card receipt and assert the mode before sending. See [c3](../../crates/goat2-parity/src/part1_demo.rs).
- **Child and restart replay.** In each case the parent and worker fake processes each recorded one `turn/start text differs`. The host wraps the first bot input with its brief and the worker input with task instructions. The fake compares full engine text with the recorded prompt. This accounts for a plausible first-turn mismatch in both roles. The exact differing first-turn strings are absent from the retained fake reports. Keep strict checks on the brief, task text and wake when reconciling the fixtures. See [apply_brief](../../crates/goat2-host-core/src/bot/mod.rs) and [fake prompt comparison](../../crates/goat2-parity/src/fake_codex.rs).

## Supplemental Linux checks

**MCP thread reads passed.** In a scrubbed shell with an isolated data home and port 0, the command below exited 0. One test passed, zero failed and seven were filtered. It exercised thread list, read, status and search on the host HTTP MCP endpoint, including the unauthenticated rejection.

```bash
cargo test --locked -p goat2-host --test mcp_client_tokens \
  client_token_http_401_without_or_invalid_and_200_with_valid_token -- --exact
```

**Hot-log compaction passed.** On 30 synthetic runs with 900 repeated characters and an 8,192 B trigger, the residual hot file measured **1,491 B**, 15 sealed segments totaled **16,481 B**, and their combined **17,972 B** compared with **135,073 B** for the uncompacted reference. A second invocation measured 1,491 + 16,474 B versus 135,051 B. Counts exclude cards and SQLite. The test also checks historical reads, restart, rebuild and subsequent appends.

To reproduce the size observation, copy [compaction.rs](../../crates/goat2-thread-store/tests/compaction.rs) beside itself as `compaction_measure_probe.rs`. Immediately after the first `same_thread(&store, &reference)`, read the logical lengths with this instrumentation. The temporary probe used the original assertions.

```rust
let hot = std::fs::metadata(log_path(dir.path(), "t")).unwrap().len();
let sizes: Vec<_> = segments(dir.path()).into_iter().map(|name| {
    std::fs::metadata(dir.path().join("threads/t").join(name)).unwrap().len()
}).collect();
let reference_bytes = std::fs::metadata(log_path(_ref_dir.path(), "t")).unwrap().len();
println!("hot={hot} sealed={sizes:?} reference={reference_bytes}");
```

```bash
mkdir -p "$s/compaction/tmp"
TMPDIR="$s/compaction/tmp" cargo test -p goat2-thread-store --test compaction_measure_probe \
  history_moves_into_segments_and_every_read_sees_the_whole_thread -- --exact --nocapture
```

Exit 0, one passed, zero failed, nine filtered. Remove the temporary probe after use.

## Packaged Mac run still required

Use an isolated macOS test account or a disposable Dev profile and free host port. Record the bundle ID, build SHA from About, bundled host SHA, macOS version, hardware, load, and whether the host was already running. Start with both the test app and its host stopped for each cold launch. Use the same recordings and count only the test processes and files.

| Conditions | What to record in the packaged Dev app |
|---|---|
| 1 | Alternate 10 and 1,000 seeded threads for seven clean restart pairs. Time app launch to the first painted, usable card list and separately time host spawn to the first cards frame. Record visible/listed card counts, both medians, paired differences, and distinct hot logs read. Apply the demo’s +100 ms and 50-log limits to the host measurement. Record recovery reads on five restarts of a 1,000-thread copy with five open runs (limit 55). |
| 2–3 | Set the run cap to two. Send to three threads, capture two Running and one Waiting for 500 ms, then all three completions. Record idle and peak resident bytes by Electron main, renderer, host and engine processes during that interval. Show an accepted human steer, the requested bot follow-up reaching its active turn as a steer, and an explicitly queued non-bot follow-up starting its second turn. |
| 4–5 | Show the bot’s MCP child start, the worker’s final summary, and that exact summary reaching the bot’s second turn. In a separate run, forcibly terminate only the disposable app/host during a worker turn. Verify the host PID is gone before relaunch. Record the interrupted run in the UI, worker engine-request counts before/after, the parent’s restart wake and resumed answer. |
| 6–7 | With the test host stopped, remove the fixture’s card index and sidecars. Compare every card before/after relaunch and record the rebuild reason and diff count. Replay the same two turns on GOAT 1 and the bundled GOAT 2 host. Record baseline and end-of-turn logical file lengths, deltas, medians, and ratio. Itemize segments, blobs and other auxiliary files separately from the demo’s counted bytes. For compaction record the trigger, residual hot length, number and total bytes of sealed segments, and verify historical pages remain readable after restart. |

Keep sanitized timings, byte counts, card diffs and UI captures with the tested build SHA.
