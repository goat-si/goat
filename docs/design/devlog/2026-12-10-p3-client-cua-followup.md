# Part 3 client core: computer-use approved apps and the follow-up send rule

## Goal
Two more pure domains of the web host layer live in `@goat2/client`, so Web and Mobile share one
implementation, with no behavior change: the C5-47 approved-apps reply check and list/revoke commands,
and the composer send-mode rule. The web host client ratchet (`host-client-lines`) goes down.

## Baseline & Audit Evidence
Baseline `origin/goat2` 6438e57aca (2026-12-10). Observed now:

- `apps/web/src/host/client.ts` was already a 78-line re-export facade over `@goat2/client`
  `HostClientCore`; `host-client-lines` stood at 178 / 178.
- `apps/web/src/host/computerUseApps.ts` and `apps/web/src/host/followUpMode.ts` imported only
  `./wire.ts` types and `@goat2/contracts-rs`: pure, with no DOM or React. The only platform touch was
  `console.error` on a malformed reply.
- `apps/web/src/host/client/{shared,attentionFeed,fleetUsageFeed,remoteProjectsFeed}.ts` were plain
  re-exports of `@goat2/client`, imported only by `client.ts`, `usage/useFleetUsageFeed.ts` and one test.
- No open PR against `goat2` touched `apps/web/src/host` (`gh pr list`, 2026-12-10).

## Decisions
- Follow the `computerUsePermissions` precedent: the core takes a required `report` callback and the
  Web shim passes `console.error` with the same arguments, keeping the public Web signatures.
- `followUpSendButtonLabels` (English button copy) stays in Web; only the rule moves.
- Fold the four re-export shims into `client.ts` and lower `host-client-lines` 178 -> 156 to the
  measured count.
- Stayed out of `notifications/*`, `providers/*`, `visualize/*`, `apps/mobile/*` and `non-null-assertions`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p3_client_cua_followup` | Part 3 client-core slice | this extraction | db3ed71438 (2026-12-10) |

## Verification Proofs
On db3ed71438's tree, observed now:

- `pnpm --filter @goat2/client test` -> 85 files, 705 tests passed; `tsc -p` clean.
- `apps/web` `vitest run src/host src/bot-home src/settings` -> 211 files, 1439 tests passed.
- `pnpm -r typecheck` -> exit 0. `pnpm check:i18n` -> 0 problems.
- `pnpm check:ratchets` -> all PASS; `host-client-lines` 156 / 156, `goat2-client-impure-imports` 0 / 0,
  `file-lines-over-1000` 0 / 0 (`packages/goat2-client/src/index.ts` at 999 lines).
- `python3 scripts/v1-lift.py --check` -> 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.

NOT RUN: browser (Playwright) suites and Rust: no Rust or rendered UI changed.

## Open Gaps
- `packages/goat2-client/src/index.ts` is at 999 of 1000 lines; the next extraction needs to split the
  barrel (for example one export block per domain file) before adding exports.
- `apps/web/src/host/client/{cache,platform}.ts` remain: they hold the browser bindings (localStorage,
  timers, window events) and belong in Web.
