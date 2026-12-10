# Multi-desktop GOAT Bot, Step 3: primary computer, failover notice, tray and notification rows

## Goal

With the Pool on (`GOAT2_POOL=1`), the owner can see which desktop answers for the Pool's main bot, pick the primary
computer (or Auto) and switch back, sees a notice when the main bot fails over because the primary computer sleeps,
and the tray and notifications open the main bot that lives on another desktop in the Bot home. With the Pool off,
nothing changes.

## Baseline & Audit Evidence

Baseline `origin/goat2` `3bcc0f7e955` (#5035, Step 1), merged with `08b12cd5830` before the PR.

- Inferred from code: `Command::PoolPrimarySet` (`crates/goat2-control/src/state.rs`) had no caller outside
  goat2-control tests, and no client could read the brain lease or the primary computer.
- Inferred from code: `pool_brain::failover_notice` (`crates/goat2-host-core/src/bot/pool_brain.rs`) had no caller;
  with no machine-local needs it returns None, so it cannot describe a plain failover of the main bot.
- Inferred from code: the tray (`apps/web/src/desktop/trayMenuFeed.ts`) and notifications
  (`apps/web/src/notifications/openThreadPatch.ts`, `ThreadNotifications.tsx`) read `botRows` alone, so the
  Pool main's remote session thread opened as a plain remote thread (Step 1 devlog, open gap 3).

## Decisions

- Contract (C4): `host_status.poolBrain` (`crates/goat2-contracts/src/pool_brain.rs`) carries this machine, the
  primary computer named (`primarySet`, absent = Auto), the one in effect, the machine answering now (live lease
  holder) and `failover` `{id, sleepingMachine, answeredBy?}`. Sent only while the switch is on and the machine
  is in a Pool with a running record; its presence also says the host answers `pool_primary_set {primary?}`
  (absent = Auto), answered with `CommandValue.poolPrimary {primarySet?}`. No separate capability flag. Ids a
  `MachineRef` refuses are left out so the status frame still serializes; `null` is refused (serde and schema).
- Failover rule (`pool_view::brain_status`, pure): the record has had a brain lease and `brain_asleep` says the
  primary computer is asleep or offline, the same rule `failover_notice` uses for the machine a request needs. No lease
  yet (a Pool starting) shows no notice. The notice id is `<primary>:<lease_seq>`, so a dismissal hides one
  failover and the next lease shows again. Clients word it in their language (`botPool.*` catalogs).
- The brain keeper refreshes the view after every tick (read from the local replica, no extra quorum traffic), and
  `pool_primary_set` refreshes it right after the record answers. A changed view wakes `subscribe_host_status`.
- `pool_primary_set` runs outside the command lock (a quorum round trip), is an owner setting (phones need
  `settings:write`), and maps the record's refusals: worker or bad id = invalid request, no record, no leader or an
  older leader = not available (retry).
- Web: Bot home Overview gets a Primary computer card (main bot only) with confirm, Switching, done with Switch back,
  and the host's reason with Try again; the main bot chat gets the failover notice with Dismiss (kept in
  `localStorage` by id). Both render only while `poolBrain` is present and add no subscription with the Pool off.
- Tray and notifications share the Step 1 Pool main reader: the tray's main row is the Pool main with its machine
  (macOS sublabel "Main bot · <machine>", in the label elsewhere) and a failover line under Bots; a notification or tray
  open of the Pool main's session thread opens the Bot home main bot and counts as on screen there. Only the Pool main
  row changes; other remote rows keep their behaviour.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_pool-ui-failover-tray` | Lane B3 | poolBrain + pool_primary_set, Bot home card and notice, tray, notifications | see PR (2026-12-10) |

## Verification Proofs

- RED (host, `brain_status` without answering/failover and the status never exposed):
  `cargo test -p goat2-host-core --lib bot::pool_view::brain_tests`: 5 failed, 4 passed. GREEN on the real code:
  `cargo test -p goat2-host-core --lib bot::pool`: 63 passed.
- Contracts: `cargo test -p goat2-contracts --test pool_brain_status --test generated`: 4 + 6 passed (the first run
  caught a schema that accepted `machine: null`; fixed with `schemars(with = "String")`).
- RED (tray and notifications on the base `trayMenuFeed.ts`, `openThreadPatch.ts`, `ThreadNotifications.tsx`):
  `vitest run src/desktop/trayPoolMain.test.ts`: 5 failed, 2 passed (the two Pool-off cases). GREEN: 7 passed.
- RED (desktop tray on the base `trayMenu.ts`/`trayMenuPayload.ts`): `node --test src/tray/trayPoolMain.test.ts`:
  3 failed, 1 passed (Pool off). GREEN: tray suite 51 passed.
- New UI (`PoolBrainUi.test.tsx`, `poolBrain.test.ts`): 9 passed, including Pool off draws nothing and sends the
  same frames as an empty Bot home.
- Review round 1 (Codex gpt-6.1-terra xhigh): APPROVE, no P0/P1, four P2s fixed forward with tests in
  `93d1c1dc55e`: the failover field's schema accepted `null` (now `schemars(with)`, schema and serde both refuse
  it); a fresh primary change could read as asleep until the new primary asked for the brain back (a failover now
  shows only after two keeper reads in a row, `pool_view::confirm_failover`, and a set's own read shows none); the
  card kept an old result after another client changed the primary; a dismissal came back when the store refused the
  write. No round 2 (only P0/P1 open one, AGENTS.md "Review rules").
- `pnpm -r typecheck` caught `pool_primary_set.machine: string` clashing with the `machine: MachineRef` routing field
  generic code spreads over command bodies (`packages/v1/client-runtime/src/goat2/commandMethod.ts`); the field is
  now `primary`.
- Final-head gates are listed in the PR.
- NOT RUN: a live two-desktop session with `GOAT2_POOL=1` (the switch stays off on the owner's machines).

## Open Gaps

1. Deep links (`apps/web/src/desktop/useDesktopBridges.ts`) and the shortcut dispatcher
   (`apps/web/src/host/client/platform.ts` `botSessionThreadId`) still read local bot rows only.
2. The primary picker lists this machine and online fleet machines; a worker is refused by the record when picked
   (the record keeps workers as desired keys, not as a list clients read).
3. No OS banner for a failover; the notice shows in the Bot home and the tray.
4. Step 4 (conversation and memory replication) is Lane B2's.
