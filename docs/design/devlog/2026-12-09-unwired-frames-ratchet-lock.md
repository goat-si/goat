# Unwired seam closure P1: remaining non-device TS frames and lowered ratchet baselines

## Goal

Close or classify the five non-device items of the `device-action-and-frame-parity` seam
(`scripts/audit-unwired-seams.ts`) and lock the gains recent merges made in
`scripts/unwired-seams-baseline.json` and `scripts/ratchets.json`.

Base: `origin/goat2` 7fc45fb11ca00d5873aef2d039b2b2357cf3c208. Branch `goat2_unwired_frames_and_ratchet_lock`.

## Baseline & Audit Evidence

`node scripts/audit-unwired-seams.ts --verbose` on the base: phone-command-wiring 2 / 12,
device-action-and-frame-parity 6 / 10 (left: `ts:client_frame:set_cards_open`,
`ts:client_frame:subscribe_fleet_summary`, `ts:device_action:shake`, `ts:host_frame:bot_proposal_changed`,
`ts:host_frame:launch_fold`, `ts:host_frame:mesh_hello`). `pnpm check:ratchets` exit 0 with four ratchets
below their ceiling: rust-file-lines-over-1000 231 / 243, unwired-stub-placeholders 41 / 45, casts-to-any 29 / 30,
goat2-host-src-lines 14396 / 14730.

| Item | Finding | Decision |
|---|---|---|
| `subscribe_fleet_summary` | Sent by `packages/v1/client-runtime/src/goat2/fleetFeed.ts` (`followGoat2Fleet`), called from `goat2/session.ts` (the GOAT 2 session the mobile app runs). The audit misses it because `isShippedClientCode` drops all of `packages/v1/`, including the GOAT 2 runtime in `client-runtime/src/goat2/`. | Audit false positive: count `packages/v1/client-runtime/src/goat2/` as shipped client code (its `testing/` doubles stay excluded as test code). |
| `mesh_hello` | Peer-stream handshake: every production sender is in `goat2-host-ws/src/ws/peer/` or `goat2-host-memory/src/memory/peer.rs`; the reader is `goat2-host-peer/src/hello.rs`; `goat2-host-mesh/src/remote_links.rs` notes a UI socket sends none. No UI client can receive it. | Internal-only: a documented peer-only exemption for the TS layer in `scripts/lib/unwired-seams.ts`; the Rust layer is still checked; an exemption naming a variant that no longer exists is reported. |
| `bot_proposal_changed` | The host publishes it on every `subscribe_cards` stream (`goat2-host-core/src/bot/proposals.rs`, `goat2-host-ws/src/ws/cards_feed.rs`); proposals are on by default (`docs/lanes/goat2_bot_redesign.md`). No GOAT 2 client reads proposals: web `host/store.ts` has no case, the web has no `list_bot_proposals` caller, mobile shows proposals only through the GOAT 1 channel gateway. The missing piece is the proposal card (`docs/lanes/goat2_p7_bot_screens.md` row 8a), a visual lift. | Stays flagged: a real user-facing frame without a client. A store slice with no reader would be a built-but-unwired stub. Needs a UI lane. |
| `set_cards_open`, `launch_fold` | Host launch-fold opt-in (`goat2-contracts/src/push.rs`, `goat2-host-ws/src/ws/push_fold.rs`); no client sends `options.foldLaunched`. `2026-12-08-perf-p0-04-05-iosurface-launch-fold.md` Open Gap 3: turning it on needs the sidebar's closed-group summary to accept the host's. | Stays flagged: a real capability whose client half changes sidebar rendering. Needs a sidebar/perf lane. |

Out of scope (brief): `ts:device_action:shake`.

## Decisions

- Fix the audit's scan scope and classify `mesh_hello`, each with a red-first unit test in
  `scripts/lib/unwired-seams.test.ts`.
- Leave the three real items in the baseline, named here and in the PR, so they cannot be lost.
- `node scripts/audit-unwired-seams.ts --update-baseline` and `node scripts/check-ratchets.ts --lower` on the result.

## Verification Proofs

Red first: with `PEER_ONLY_HOST_FRAMES` empty and the old `isShippedClientCode` scope, the two new tests in
`scripts/lib/unwired-seams.test.ts` failed (`isShippedClientCode(".../goat2/fleetFeed.ts")` false; mesh_hello had no
rationale). After the change:

- `node --test scripts/lib/*.test.ts`: 86 tests, 86 pass, 0 fail.
- `node scripts/audit-unwired-seams.ts --update-baseline`: phone-command-wiring 12 -> 2, device-action-and-frame-parity
  10 -> 4 (`ts:client_frame:set_cards_open`, `ts:device_action:shake`, `ts:host_frame:bot_proposal_changed`,
  `ts:host_frame:launch_fold`).
- `node scripts/check-ratchets.ts --lower`: rust-file-lines-over-1000 243 -> 231, unwired-stub-placeholders 45 -> 41,
  casts-to-any 30 -> 29, goat2-host-src-lines 14730 -> 14396. `pnpm check:ratchets` exit 0, nothing lowerable.
- `pnpm -r --if-present typecheck` exit 0; `node scripts/check-discipline.ts` 0 findings.

NOT RUN: cargo check / cargo test (no Rust file changes); vitest (no app or package source changes).

Reviews (Codex `xai/grok-4.7`, owner instruction relayed by the coordinator): A-gate on the plan PASS, no P0/P1; one
P3 (a static exemption cannot notice a future UI path that starts emitting `mesh_hello`), accepted as a limit of the
static audit. C-gate on b0240497af681cae695e360c5541fb569a1368b2 PASS, no findings; it reran the tests (10 / 10), the
audit (exit 0, 4 / 4) and `pnpm check:ratchets` (exit 0) and confirmed the tests fail without the change.

## Open Gaps

1. `bot_proposal_changed`: GOAT 2 proposal card for web and mobile (lift of GOAT 1 GoatBotProposalCard, list and
   resolve via `list_bot_proposals` / `resolve_bot_proposal`). Visual; needs a UI lane.
2. `set_cards_open` / `launch_fold`: client opt-in to the host launch fold; needs the sidebar's closed-group summary
   to accept the host's (perf devlog 2026-12-08 Open Gap 3).

