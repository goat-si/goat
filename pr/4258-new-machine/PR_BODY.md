## Summary

A newly joined machine came up with every built-in provider switched on, and `host.status` reported each one as `status: "error"`, including providers that are simply not installed there (Closes #4258). The fleet view looked broken although nothing was wrong except missing setup.

**Cause.** `Providers::open` seeded every built-in driver slot with `enabled: true`, and every settings save wrote that seeded value to `provider-instances.json`, so a host could not tell a slot the person turned on from one GOAT filled in. Drivers report a missing CLI and a signed-out CLI as `error`, and the Providers screen showed them as red "Not found on this Mac" / "Needs sign-in".

**Behaviour now.**

- **Host defaults** (`crates/goat2-host-engines/src/providers/mod.rs`): built-in slots the person never set are GOAT's to decide (`autoEnabled`). Their check runs even while off: a provider that is not installed on the machine is switched off and its row reads `status: disabled, installed: false, cli: missing`; once it is installed, the next check switches it on. A check that cannot tell (timeout, failure) changes nothing. A person's choice (Settings switch, `provider.update` / `provider.set_enabled`, `provider.set_default`) is never moved.
- **Existing hosts**: a slot from an older file that is still exactly as GOAT seeded it (on, no name, settings, variables or sign-in values) is handed to GOAT; anything the person switched off, named or configured stays theirs. Decisions are saved only when the settings file already exists, so a fresh install still gets the GOAT 2 (Dev) import offer.
- **Status mapping**: `host.status` / peer status provider rows gain `needs: "install" | "sign_in"` for switched-on providers (additive; older peers ignore it). `provider.diagnose` explains a provider GOAT switched off as not installed (existing v1 reasons `disabled` + `executable_missing`).
- **Settings and model picker**: a missing CLI reads **Not installed** and a signed-out one **Needs sign-in**, both blue ("needs you"); red stays for an installed provider that is broken. In *Add a provider*, a provider GOAT switched off reads "Not installed" with "Install X on this computer, then refresh." (or "1-click install") instead of "Not checked"; the welcome list offers its install. The model picker's rail dot follows the same colours. No new strings.

**GOAT 1** (`packages/contracts/src/settings.ts:1408-1432` at `origin/dev`) turns on only `codex` and `claudeAgent` for unconfigured slots. GOAT 2 follows the install state instead, so a machine with Cursor or OpenCode installed keeps them and one without Codex does not list it as broken. GOAT 1's summary (`providerStatus.ts`) also checks not-installed and signed-out before error, but colours them by status (red); this PR makes them neutral as the issue asks.

**Migration tradeoff (review P2, kept):** an older file cannot tell a slot the person turned off and on again from one never touched. The worst case is a provider the person turned on that is not installed: it is switched off (it could not run) and switches back on by itself once installed.

Out of scope, follow-ups: issue requests 2 (offer to copy the primary machine's enable list on join) and 3 (per-machine setup checklist).

Lifted vs new: no files lifted; the default rule and status order were read from GOAT 1 (cited above). Devlog: `docs/design/devlog/2026-12-07-new-machine-providers.md`.

## Verification

- Red first, host: `cargo test -p goat2-host-core --lib first_run_tests` (3 tests: new machine, the person's choice, older machine) failed on the base code (cursor stayed `enabled: true, status: error`), and the review-fix assertions (no settings file before the Dev import; restart with an inconclusive check) failed on the round-1 commit; all 3 pass now.
- Red first, screen: `apps/web/src/providers/ProvidersMode.newMachine.test.tsx` failed 2/2 on the base `view.ts` ("Not found on this Mac"; no "Not installed" in the catalog); passes now.
- `cargo test -p goat2-host-engines -p goat2-host-peer -p goat2-host-ports -p goat2-host-core`: all green (host-core lib 1257 passed, 0 failed).
- `cargo clippy -p goat2-host-engines -p goat2-host-peer -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings`: clean. `cargo fmt --check` on those crates: clean.
- `pnpm -r typecheck`: pass. `pnpm check:ratchets`: pass. Web vitest `src/providers src/onboarding`: 35 files, 267 tests pass.
- `GOAT_V1_LIFT_SOURCE=~/Developer/goat python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Local review (Codex gpt-6.1-terra xhigh): round 1 CHANGES (P1 Dev import, P2 restart row: fixed; P2 migration: kept, above), round 2 APPROVE @ `2164c6a990`.

NOT RUN: `cargo test -p goat2-host` integration suites (not a touched crate; left to the coordinator's sweep), Playwright e2e `apps/web/e2e/providers.spec.ts`, macOS post-merge host run.


## Screenshots

Dev scene `?fake=new-machine` (`newMachineProviderEntries`: Codex ready, Claude signed out, Cursor switched on but not installed, the rest not installed). Before = base `view.ts` fed what the old host sent (every built-in on, missing ones as `error`).

| | Before | After |
|---|---|---|
| Settings → Providers | ![before providers](https://raw.githubusercontent.com/goat-si/goat/ad60127d415c1ec811c40dcc3254cb7cd9a34bff/pr/4258-new-machine/before-providers.png) | ![after providers](https://raw.githubusercontent.com/goat-si/goat/ad60127d415c1ec811c40dcc3254cb7cd9a34bff/pr/4258-new-machine/after-providers.png) |
| Add a provider | ![before catalog](https://raw.githubusercontent.com/goat-si/goat/ad60127d415c1ec811c40dcc3254cb7cd9a34bff/pr/4258-new-machine/before-catalog.png) | ![after catalog](https://raw.githubusercontent.com/goat-si/goat/ad60127d415c1ec811c40dcc3254cb7cd9a34bff/pr/4258-new-machine/after-catalog.png) |

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed.
- [x] Security-sensitive changes (auth, secrets, sandbox/permissions, Pen 2, workflows, release) were explicitly reviewed and preserve GOAT 2's `full-access` default unless an owner decision states otherwise.
- [x] Contributor attribution (`Co-authored-by:` with GitHub-linked email) is preserved if carrying another author's work.
