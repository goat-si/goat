# Wire budget (P14-1)

`pnpm report:wire` measures what a client receives in 30 deterministic scenarios and fails when any of them sends
more, or decodes to less, than `budgets.json` allows.

| file | what it does |
|---|---|
| `crates/goat2-host-ws/tests/wire_budget.rs` (+ `wire_budget/*.rs`) | the 30 scenarios and the gate; `WIRE_REPORT_JSON=<path>` writes one JSON row per scenario |
| `crates/goat2-host-ws/tests/route_wire_classification.rs` | every production GET route of the `goat2-host*` crates has a wire class |
| `budgets.json` | ceilings, floors and P14-3 targets: the only place budgets live (not `scripts/ratchets.json`) |
| `run.ts` | `pnpm report:wire`: runs the test, checks the report again, prints the table (`--tighten`, `--bless`) |
| `diff.ts` | the downward-only ratchet of `budgets.json` against a base commit; `--reports a b` compares two reports |
| `lib.ts`, `wire.test.ts` | the shared checks and their tests (`node --test scripts/metrics/wire/wire.test.ts`) |

## The four assertions

Each scenario holds `wire <= ceilingWire`, `decoded <= ceilingDecoded`, `wire / decoded >= floorRatio` and
integrity: the payload rebuilds its source losslessly (thread lines against the store, cards against
`cards_after`, streamed text against the stream) or hashes to the source's SHA-256 (settings, providers, fleet,
media bodies). `wire` counts payload bytes (WebSocket message payloads, HTTP bodies; framing and headers excluded);
`decoded` is the same after zstd is undone.

Rings: **A** in process (frames serialized as the WebSocket writer serializes them), **B** the real WebSocket router
on loopback over a real thread store, **C** the peer stream codec (`peer_ws.zstd/1`) and the real asset route.
Streaming scenarios run the real `Streams` coalescer on a paused clock after a real-clock subscribe, so each delta
and flush happens at its scheduled virtual time.

The store stamps lines with the wall clock (RFC 3339, nanoseconds, trailing zeros trimmed) and epochs and blob names
are random, so the harness counts a frame with those values replaced by fixed ones at full width
(`host::measured`): every row is the same on every run and never under the length that was sent.

## Changing a budget

- Lower: `pnpm report:wire -- --tighten` (or `node scripts/metrics/wire/run.ts --tighten`) moves each ceiling down to the measurement plus headroom (2%, at least
  16 B, rounded up to 16 B). It never raises one.
- Raise (a frame really grew): `node scripts/metrics/wire/run.ts --bless` and a line
  `Wire-Budget-Raise: <scenario>: <reason>` in a commit message or the PR description. The workflow runs
  `diff.ts --base HEAD^1 --head HEAD`, which fails a raised ceiling, a lowered floor or a removed or renumbered
  scenario without that line.
- A new GET route: add it to `ROUTES` in `route_wire_classification.rs` as `Snapshot` (behind
  `http_wire::snapshot`), `NoStore`, `Stream`, `Media` or `Exempt("reason")`.

Baseline, targets and decisions: `docs/design/devlog/2026-12-12-p14-1-report-wire.md`.
