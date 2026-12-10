# Mobile Bot Pool parity: primary computer card, failover notice, 2-axis availability

## Goal

With the Pool on (`GOAT2_POOL=1`), the phone shows what the desktop Bot home shows for the Pool's main bot: which
desktop answers now (the brain), whether the primary computer is awake, the primary computer picker (or Auto) with
confirm, Switching, done with Switch back and the host's reason with Try again, and the failover notice in the main
bot chat with Dismiss. With the Pool off (no `host_status.poolBrain`), the phone draws nothing new.

## Baseline & Audit Evidence

Baseline `origin/goat2` `eeb47bb7e7a`.

- Inferred from code: the Pool brain derivations (`poolPrimaryChoices`, `poolMachineName`, dismissal parsing,
  the pool_primary_set frame) lived only in `apps/web/src/bot-home/poolBrain.ts`.
- Inferred from code: the phone reaches its host only through `packages/v1/client-runtime/src/goat2/session.ts`; its
  host_status handler forwarded booleans only and no session method sent `pool_primary_set`, so
  `scripts/surface-parity.json` kept `client:pool_primary_set.mobile` as `tracked:baseline`.
- The host already lets a phone send `pool_primary_set` with the `settings:write` scope
  (`crates/goat2-host-ws/src/ws/phone_policy.rs`) and already sends `poolBrain` on the phone's host_status feed
  (`crates/goat2-host-ws/src/ws/feeds_status.rs`); no host or contract change was needed.

## Decisions

- One home for the reading: `packages/goat2-client/src/appState/poolBrain.ts` (`@goat2/client/pool-brain`, pure, imports
  only `@goat2/contracts-rs`): Pool machines from the fleet, choices, the frame and its outcome, dismissal lists,
  `visibleFailover(brain, dismissed)`, `poolAvailability` (brain online/offline x primary awake/asleep/unknown:
  primary, elsewhere, standIn, waiting, starting) and a per-environment owned store for the phone session. The web
  imports it (`scripts/surface-parity.json` sharedCore entry `pool-brain`).
- Phone wiring (owner-approved additive edit in `packages/v1/client-runtime`, 2026-12-11): `goat2/poolBrainMethods.ts`
  registers `goat2.poolPrimarySet`; `session.ts` feeds `frame.poolBrain` into the store from its one host_status
  subscription and clears it when the session ends. A newer session takes a machine's value over.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_mobile-pool-parity` | Mobile Bot Pool parity lead | shared core, web onto it, phone session wiring, mobile UI | see PR (2026-12-11) |

## Verification Proofs

- RED (session wiring, before the register line and the host_status feed):
  `vp test run src/goat2/poolBrainMethods.test.ts`: 2 failed (method not registered; poolBrain never reached the store),
  2 passed. GREEN with the five related client-runtime files: 53 passed.
- `@goat2/client` `src/appState/poolBrain.test.ts`: 6 passed; web pool tests (`poolBrain.test.ts`, `PoolBrainUi.test.tsx`,
  `trayPoolMain.test.ts`): 18 passed unchanged in their assertions.
- `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-surface-parity.ts`: 0 findings, tracked baseline 22 -> 21.
- Mobile UI proofs and final-head gates: see below and the PR.

## Open Gaps

1. NOT RUN: a populated simulator capture of the Pool card and notice. The host sends `poolBrain` only with
   `GOAT2_POOL=1` and a control record of more than one machine; `scripts/mobile-paired-e2e.ts` starts one scratch host.
