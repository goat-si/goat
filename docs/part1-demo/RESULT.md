# Part 1 demo result

**PASS**: 7 of 7 done criteria (PRD part1/index.md "완료 조건") pass against a real goat2-host.

Run: `cargo run -p goat2-parity --bin goat2-parity-part1-demo -- --v1-root <v1 export> --out docs/part1-demo` at `4fe708a54884fc6c8c7a4d032eb0a21ee15a1f80`, 118 s. The host is the real `goat2-host` binary with lane B's Codex driver; the Codex app-server is `goat2-parity-fake-codex` replaying GOAT v1 recordings (no model calls). Evidence per criterion: `docs/part1-demo/evidence/c<N>.json`.

| # | Criterion | Result | Numbers | Evidence |
|---|---|---|---|---|
| 1 | Startup reads only cards; 1,000 threads start about as fast as 10 | PASS | spawn to first cards frame (median of 5 restarts): 10 threads 67.5 ms, 1,000 threads 357.1 ms (+289.6 ms; budget 500 ms; store open 2.8 vs 39.9 ms); goat.jsonl files the store opened: 0; the host then reads up to 50 recent logs for send de-duplication | [c1.json](evidence/c1.json) |
| 2 | Three threads at once with cap 2: two Running, one Waiting | PASS | cards stream: seen (2 running + 1 waiting, status queued), held 500 ms; most running at once 2; all 3 then finished completed: true | [c2.json](evidence/c2.json) |
| 3 | Extra message into a running thread follows the fixed default (steer for a person, followup for a bot) | PASS | person thread: default steer, delivered as steer (accepted) into the running turn, 1 run; bot thread: default followup, not steered, became run 2 after run 1: true | [c3.json](evidence/c3.json) |
| 4 | Main bot starts a worker with MCP thread.start; the worker's result wakes the bot, which answers | PASS | bot turn called MCP goat_call thread.start on the host (1 call ok); worker finished completed; bot got child.reported and a child input, woke into run 2: true, answered in run 2: true | [c4.json](evidence/c4.json) |
| 5 | kill -9 mid-run: the run is interrupted, nothing is re-sent, the waiting bot wakes with 'interrupted by restart' | PASS | after SIGKILL and restart the worker's run ended interrupted: true; worker runs 1, worker engine requests 5 before and 5 after (no re-send); bot got child.reported interrupted_by_restart and woke into a new run: true | [c5.json](evidence/c5.json) |
| 6 | Delete cards.sqlite; the restart rebuilds the index from the thread folders with the same cards | PASS | 3 thread folders; removed ["cards.sqlite"]; store_open index {"kind":"rebuilt","reason":"missing","complete":true}; 3 cards before, 3 after, 0 differ | [c6.json](evidence/c6.json) |
| 7 | Bytes stored per turn, same conversation on GOAT 1 and GOAT 2 | PASS | median bytes per turn: GOAT 1 190464 (statev2.sqlite + WAL after checkpoint; turns 180224, 200704), GOAT 2 3804 (goat.jsonl + card.json; turns 4560, 3047); GOAT 1 / GOAT 2 = 50.1x | [c7.json](evidence/c7.json) |

How each criterion is measured: the doc comment of its function in `crates/goat2-parity/src/part1_demo.rs`. Recordings (GOAT v1 916b5ccc): `simple_turn` (criteria 1, 2, 4, 5), `message_steering` and `queued_turn` (3), `provider_thread_resume` (5, the bot's resumed session), `multi_turn` (7), composed per criterion with fresh native ids. Texts the host writes (child results, restart wakes) are not compared. In criteria 4 and 5 the agent's tool call is the fake Codex calling the host's MCP endpoint with the URL and bearer token GOAT passed it in thread/start.
