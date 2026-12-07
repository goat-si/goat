# A new machine turns on only the providers installed there (goat#4258)

Branch `goat2_fix_4258_new_machine_providers`, base `origin/goat2` @ `6a58c05b5aa`.

## Problem

A newly joined machine (second Mac joined over Pen) listed all 10 built-in providers switched on, and `host.status`
reported every one as `status: "error"`, including providers simply not installed there. Cause:
`Providers::open` (`crates/goat2-host-engines/src/providers/mod.rs`) seeded every built-in driver slot with
`enabled: true`, and every save wrote that default to `provider-instances.json`, so a host could not tell a slot the
person turned on from one GOAT seeded. Drivers report a missing CLI and a signed-out CLI as `status: "error"`, and the
Providers screen showed "Not found on this Mac" and "Needs sign-in" in red.

## GOAT 1 reference (origin/dev `98ff572b9`)

- `packages/contracts/src/settings.ts:1408-1432`: an unconfigured default slot is on only for `codex` and
  `claudeAgent`; every other built-in driver defaults to off. A configured `enabled` always wins.
- `apps/web/src/components/settings/providerStatus.ts` (`getProviderSummary`): disabled, then "Not found" for
  `!installed`, then "Not authenticated", before "Unavailable" for `error`; the dot still follows `status`, so a missing
  CLI is red in v1 too.
- `packages/contracts/src/providerDiagnosis.ts`: closed list of diagnosis reasons (no new reason added here).

GOAT 2 differs on one point, on purpose: an untouched slot follows the install state rather than a fixed codex/claude
list, so a machine with Cursor or OpenCode installed keeps them, and one without Codex does not list Codex as broken.

## Decision

1. `ProviderInstance.auto_enabled` (`autoEnabled` in the file): `Some(true)` = GOAT decides; `Some(false)` = the person
   set it; unset = a person's write (saved as `false`) or a file from before this change.
2. Seeded built-in slots are `Some(true)`. The probe of such a slot runs even while off; a check that finds the
   provider not installed (`installed: false` or `cli: missing`) switches it off and its row becomes
   `status: disabled, installed: false, cli: missing`; a check that finds it installed switches it on. A check that
   cannot tell (timeout, failure before the CLI was found) changes nothing. Decisions are saved after the checks.
3. Migration: a slot from an older file that is still exactly as seeded (on, id = driver, no name, config, variables
   or sign-in values) becomes `Some(true)`. A slot the person switched off, named or configured stays theirs.
4. Any person write (`set_provider_instance`, `provider.update`/`set_enabled` with `enabled`) makes the slot theirs.
   A check that lands while a writer saves keeps its decision (`apply_settings`).
5. `host.status` / peer status provider rows gain `needs: install | sign_in` for switched-on providers (additive,
   older peers ignore it). `provider.diagnose` explains a slot GOAT switched off with the existing `disabled` and
   `executable_missing` reasons.
6. Web: missing CLI reads "Not installed" (blue) whether or not GOAT can install it; signed out reads "Needs sign-in"
   (blue); red stays for installed-and-broken. The catalog and the welcome list read the host's not-installed row as
   known missing (catalog shows "Not installed" with "Install X on this computer, then refresh." in the row).
   No new strings.

Out of scope (issue requests 2 and 3): copying the primary machine's enable list on join and a per-machine setup
checklist; follow-up.

## Review

Round 1 (Codex gpt-6.1-terra xhigh, read-only, HEAD `a1896cb45c0`): CHANGES.

- P1 fixed: saving GOAT's decisions created `provider-instances.json` on a fresh host, so the GOAT 2 (Dev) import
  (`import_if_absent`, `crates/goat2-host-core/src/dev_import.rs`) saw a file and skipped the person's providers.
  `save_decided` now never creates the file (checked under the same writer mutex as the import); a host with only
  GOAT's defaults decides again at each start. Red-first in `a_new_machine_switches_on_only_the_providers_installed_there`.
- P2 fixed: after a restart, a slot GOAT switched off whose first check cannot tell (timeout, failure) kept a
  status-only row (`installed: true`). It now keeps or rebuilds its not-installed row. Red-first in
  `an_older_machine_hands_over_only_the_slots_nobody_set`. Same change: status-only rows count as "cannot tell",
  never as "installed" (found while waiting for the review).
- P2 kept, by decision: an older file cannot tell a slot the person turned off and on again from one never touched
  (both are a bare `enabled: true`). The brief asks to migrate untouched slots, and the second machine in #4258 is
  exactly such a file. The worst case is a provider the person turned on that is not installed: it is switched off
  (it could not run) and switches back on by itself once installed, so no working choice is lost.

## Verification

- Red first, host: `cargo test -p goat2-host-core --lib first_run_tests` failed 3/3 on the base engines file (cursor
  stayed `enabled: true`, `status: error`), passes 3/3 with the fix.
- Red first, screen: `apps/web/src/providers/ProvidersMode.newMachine.test.tsx` failed 2/2 on the base `view.ts`
  ("Not found on this Mac"; catalog without "Not installed"), passes with the fix.
- `cargo test -p goat2-host-engines -p goat2-host-peer -p goat2-host-ports -p goat2-host-core`: all green
  (host-core lib 1257 passed). `cargo clippy` on the same crates with `--all-targets -D warnings`: clean. `cargo fmt`.
- `pnpm -r typecheck`, `pnpm check:ratchets`, web vitest `src/providers src/onboarding`: green.
- Screenshots: dev scene `?fake=new-machine` (`apps/web/src/host/fakeProviders.ts` `newMachineProviderEntries`), before
  = base `view.ts` with the old host shape (all on, missing as error).

NOT RUN: `cargo test -p goat2-host` integration suites (not a touched crate; covered by the desk/CI sweep), macOS
post-merge host run, Playwright e2e `providers.spec.ts`.
