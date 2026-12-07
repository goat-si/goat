# goat2-client pilot: one shared machine-interest coordinator and failed-start rule for Web and Mobile

## Goal

Web (`apps/web/src/host/`) and Mobile (`packages/v1/client-runtime/src/goat2/`) each carry their own copy of the
same GOAT 2 host-protocol state. This first pilot slice adds a platform-neutral TypeScript package,
`packages/goat2-client` (`@goat2/client`), that depends only on `@goat2/contracts-rs` (no DOM, Electron or React
Native), moves the two most self-contained duplicated pieces into it, and makes both clients consume it with no
change in behaviour.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `4351cfd546` (2026-12-07). Observed by reading the code at that commit:

- `apps/web/src/host/machineInterest.ts` and `packages/v1/client-runtime/src/goat2/machineInterest.ts` are the same
  154/153-line `MachineInterestCoordinator`, with one difference in `syncEntry` when the effective level drops to
  summary (hidden document or last hold released):
  - Web resets `opened` and drops the entry once no hold remains, so the next elevation sends `open_machine` again
    ("once per elevated session", web commit `67fa11a9745`).
  - Mobile keeps `opened` (and keeps the entry while `opened`), so `open_machine` goes out once per WebSocket
    connection. `packages/v1/client-runtime/src/goat2/fleetInterest.test.ts:120-127` pins this: un-hiding restores
    `focus` for the selected peer with no second `open`.
- `isFailedStartHold` and its summary string exist in `apps/web/src/host/cardSelectors.ts:11-36` and
  `packages/v1/client-runtime/src/goat2/shellProjection.ts:103-114` with the same six conditions; web types the
  input structurally (and accepts null), mobile takes a `ThreadCard`.
  `apps/web/src/v1/seam/goat2/sidebar/failedMarks.test.tsx:190-195` pins the string against
  `crates/goat2-host-core/src/core/actor.rs`.
- The rest of `shellProjection.ts` projects into v1 `@goat/contracts` `OrchestrationV2*` shapes (Effect Schema),
  which the web does not use; it cannot move into a package that depends only on `@goat2/contracts-rs`.
- No knip config exists in this repository; `scripts/check-layers.py` checks Cargo crates only.

## Plan (P)

1. New package `packages/goat2-client`, name `@goat2/client`, dependency `@goat2/contracts-rs` only, `typecheck` and
   `test` scripts (vitest, node environment), same shape as `packages/usage-model`.
   - `src/ports.ts`: `HostTransportPort<F>` (`send(frame)`, fire-and-forget; the platform adds request ids and
     error handling) and `StoragePort` (synchronous string key/value, `getItem`/`setItem`/`removeItem`).
   - `src/machineInterest.ts`: the coordinator, with `openMachineOnce: "per-elevation" | "per-connection"`
     (constructor option, default `"per-elevation"`, the web behaviour) so each client keeps its current behaviour,
     plus `machineInterestSinkFromTransport(transport)` that maps the sink onto `open_machine` /
     `set_machine_interest` frames.
   - `src/failedStart.ts`: `FAILED_START_SUMMARY` and `isFailedStartHold` (web's structural, null-accepting type).
   - `src/index.ts` barrel; unit tests for both open policies, the sink and the failed-start rule.
2. Web: delete `apps/web/src/host/machineInterest.ts`; `client.ts` and `machineInterest.test.tsx` import from
   `@goat2/client` (web keeps its own sink: it tracks open state). `cardSelectors.ts` imports
   `FAILED_START_SUMMARY`/`isFailedStartHold` from `@goat2/client` and exports them again, so its call sites
   stay unchanged. The web coordinator unit test stays where it is and now runs against the shared module.
3. Mobile: delete `packages/v1/client-runtime/src/goat2/machineInterest.ts`; `fleetInterest.ts` builds its
   coordinator from `@goat2/client` with `openMachineOnce: "per-connection"`; `session.ts` builds the fleet sink
   with `machineInterestSinkFromTransport({ send: (frame) => send(wire.command(frame)) })`: the existing `send`
   still runs each lazy command Effect with `Effect.runFork` and logs a failure. The fleet path no longer goes through
   `normalizeGoat2MachineInterestLevel`, which maps only `"none"` (the coordinator never emits it); the public
   `openGoat2Machine`/`setGoat2MachineInterest` helpers and their RPC handlers keep it. `shellProjection.ts`
   imports `isFailedStartHold` and exports it again for `shellMethod.ts`.
4. Dependencies: `"@goat2/client": "workspace:*"` in `apps/web` and `packages/v1/client-runtime`;
   `pnpm install` updates `pnpm-lock.yaml`. CI path filters: add `packages/goat2-client/` to the Rust-free path
   lists (`.github/workflows/ci.yml`, `scripts/ci-select-rust-crates.py` with its test, `scripts/lane-merge.sh`) so
   later edits to this pure TS package do not start Rust checks, and to the `v1-packages.yml` paths and the
   `lane-merge.sh` mobile gate so they still run the phone suites that consume it.
5. `docs/structure/` is owner-edited: the new package row for `00_map.md`/`40_deps.md` is proposed in the lane
   report, not edited here.

## Audit (A)

Terra (gpt-6.1-terra xhigh) P/A round 1 at `4351cfd546`: CHANGES. Dispositions:

1. P1 Effect execution on the phone: accepted, the sink wraps `wire.command` in the existing `send` (plan 3).
2. P2 package-only edits skipping phone suites: accepted, `v1-packages.yml` paths and `mobile_gate` (plan 4).
3. P2 concrete verification matrix: accepted, see Verification Proofs.
4. P3 re-export without a local binding: accepted, both files import and then export.
5. `StoragePort`: exported as a type only, with no runtime adapter or consumer; a real consumer is an open gap.

## Check (C)

Terra (gpt-6.1-terra xhigh) C round 1 at `8abb74d922` (rebased on `b2456a140d`): APPROVE, no P0/P1. It verified
every P/A disposition against the code. Fixed forward in the next commit:

1. P2 the package's own tests ran in no CI job or landing gate: `v1-packages.yml` now tests
   `./packages/goat2-client` beside `./packages/v1/*` (the workflow already triggers on `packages/goat2-client/**`),
   and the lane-merge mobile gate runs `pnpm --filter @goat2/client test` before the mobile suite.
2. P3 this entry named only the pre-rebase base: the table and proofs below now give both SHAs.

## Decisions

- Keep both open-machine policies behind an explicit option instead of choosing one: the brief requires zero
  behaviour change, and mobile's tests pin the per-connection policy. Converging them is a follow-up decision for the
  owner.
- `StoragePort` is type-only in this slice (owner brief asks for the port; Terra P/A: no fabricated stub).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r3_l1_goat2_client_pilot` | R3-L1 | this pilot | base `4351cfd546` (2026-12-07) |
| `goat2_r3_l1_goat2_client_pilot` | R3-L1 | rebased onto `b2456a140d`; PR #4274 | `8abb74d922` (Terra C APPROVE), then the C-fix commit (2026-12-07) |

## Verification Proofs

Observed on the commit over base `4351cfd546` before the rebase (2026-12-07, one lane Mac, not the owner's daily
machine):

- Differential trace check (scratch, not committed): 20,000 seeded random traces of hold / release / double release /
  hide / show / connect / disconnect over 3 machines with renamed refs. The shared coordinator emitted exactly the
  frame stream of the base web file (default policy) and of the base mobile file (`per-connection`): 0 mismatches.
  The two base files disagreed on 1,022 of those traces, so the check sees the policy difference.
- `pnpm --filter @goat2/client test`: 2 files, 14 tests passed (both policies, where they differ, renamed refs,
  reconnect, initially hidden, transport frames; failed-start positive, null and every negative condition);
  `tsc -p tsconfig.json` clean.
- `pnpm -r --workspace-concurrency 4 typecheck`: exit 0 (web incl. `tsconfig.v1.json`, mobile, client-runtime).
- `apps/web` `vitest run --project unit`: 769 files, 5,252 passed, 1 skipped (includes the unchanged
  `machineInterest.test.tsx` coordinator, FleetMode/Settings/visibility/reconnect/useThread tests, and
  `failedMarks.test.tsx` pinning the summary against `actor.rs`).
- `packages/v1/client-runtime` `pnpm test`: 449 files, 5,079 passed (includes `fleetInterest.test.ts`, whose
  first test drives the new transport sink through `makeGoat2RpcSession` and a host double, and the shell
  projection suites).
- `pnpm --filter @goat/mobile test --maxWorkers=6`: 799 files, 7,785 passed, 1 skipped.
- `pnpm check:ratchets`: exit 0.
- `python3 scripts/ci-select-rust-crates.test.py`: 14 passed; a `packages/goat2-client/` path now selects no Rust
  (before: `--workspace`).
- `pnpm --filter @goat2/web build`: built; the failed-start summary is in the main chunk.
- `expo export --platform ios` (scratch output): iOS bundled 6,136 modules; the Hermes bundle carries the shared code.

Rerun after the rebase on `8abb74d922`: `pnpm install --frozen-lockfile`; typecheck of `@goat2/client`,
`@goat2/web`, `@goat/client-runtime`, `@goat/mobile`; `pnpm --filter @goat2/client test` (14 passed);
`pnpm check:ratchets`; `node scripts/check-discipline.ts HEAD^1 HEAD` (0 findings): all exit 0. The full web,
client-runtime and mobile suites, web build and Metro export were not rerun after the rebase (upstream touched none
of the changed files except the two workflow files).

C-fix commit: the new `v1-packages.yml` filter runs 2 files / 14 tests; `actionlint` clean; `bash -n
scripts/lane-merge.sh` clean. `bash scripts/test-lane-merge.sh` reports 48 failures with this branch's script and
the same 48 with `origin/goat2`'s script (`b2456a140d`, swapped in temporarily): the gate's discipline step cannot
find `scripts/check-discipline.ts` in the harness's fixture repositories, so the failures predate this change.

## Open Gaps (harness)

- `scripts/test-lane-merge.sh` fixtures lack `scripts/check-discipline.ts` (48 failures on `b2456a140d`); outside
  this lane's scope, reported to the origin thread.

NOT RUN: Android Metro export; real phone or simulator session; live host / Dev app; Playwright and browser suites;
full Rust suites (no Rust changed).

## Open Gaps

1. `StoragePort` has no consumer yet; the next slice that moves persisted client state wires it on both clients.
2. The two open-machine policies stay separate behind `openMachineOnce`; converging them is an owner decision.
3. `docs/structure/00_map.md` and `40_deps.md` need a `packages/goat2-client` row (owner-edited; proposed in the
   lane report).
4. Next candidates to survey (inferred from file names, not yet compared): thread identity and launcher owner keys
   (`apps/web/src/host/threadIdentity.ts`, `packages/v1/client-runtime/src/goat2/launcherOwner.ts`).
