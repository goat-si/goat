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
  subscription and clears it when the session ends. A newer session takes a machine's value over; the older session's
  late statuses and its finalizer are ignored after that.
- Availability axes: the brain is online while a desktop answers; the primary computer reads awake only while it is the
  one answering, asleep while the host shows a failover, and unknown otherwise (the host holds an unconfirmed failover
  back and shows none before the first brain lease, `crates/goat2-host-core/src/bot/pool_view.rs`).
- Mobile surfaces: the Primary computer card is on the main bot's Home (`MobileBotWork`, the phone's counterpart of the
  desktop Bot home Overview), loaded lazily only while `poolBrain` is present; the failover notice sits in the main bot
  chat (`GoatBotScreen`), never for a member bot. Dismissals are kept per phone in SecureStore, as the phone keeps its
  other bot dismissals (`mobileBotNameRowDismissed.ts`). Copy is in all nine mobile catalogs; icons (`brain`,
  `desktopcomputer`, `moon`) already have Android Tabler mappings.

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
- RED (mobile chat wiring, before the banner was placed): `vitest run --project react
  src/features/goat-bot/GoatBotScreen.appearance.test.tsx -t 'shows a failover in the main bot chat'`: 1 failed. GREEN:
  GoatBot screen, Home, pool, AppSymbol, i18n and coverage suites 37 files, 2138 passed; `@goat/mobile` typecheck 0.
- Review round 1 (Codex gpt-6.1-terra high): APPROVE, no P0/P1. Two P2s fixed forward red-first in `1da1886b48a`
  (`poolBrain.test.ts` on the previous code: 2 failed, 5 passed; with the fix 7 passed): an older session's late status
  could take the store back and its finalizer then removed the newer value; the primary computer read awake with no
  evidence. No round 2 (only P0/P1 open one).
- Final gates on the branch: `@goat2/client` suite 124 files, 1249 passed; `pnpm -r --workspace-concurrency=1 typecheck`
  0; `pnpm check:ratchets` 0; `pnpm check:i18n` 0 problems; `pnpm check:parity` 0 findings; `check-discipline` 0 findings.
- NOT RUN: full `goat2-host-device` tests (not on this machine by rule); no Rust changed.

## Open Gaps

1. NOT RUN: a populated simulator capture of the Pool card and notice. The host sends `poolBrain` only with
   `GOAT2_POOL=1` and a control record of more than one machine; `scripts/mobile-paired-e2e.ts` starts one scratch host.
2. The desktop tray shows the failover line (`apps/web/src/desktop/trayMenuFeed.ts`); the phone has no tray, and an OS
   notification for a failover is still missing on every surface (the desktop devlog's open gap 3).
