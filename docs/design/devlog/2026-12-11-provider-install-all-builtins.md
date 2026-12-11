# Install and add for every built-in provider, and finding a CLI installed in a terminal (2026-12-11)

Owner report: with Antigravity not installed, installing the `agy` CLI in a terminal did not make it appear in Settings >
Providers > Add provider, and Antigravity (also Muse Code and fx) had no Install and add. Base `origin/goat2` at
`0a3179bf651`.

## Causes

| Symptom | Cause |
|---|---|
| No Install and add for Antigravity, Muse Code, fx | `crates/goat2-host-engines/src/providers/install_recipes.rs` `RECIPES` listed 7 drivers; the others got `setup.canInstall: false` and the catalog row had no action (`apps/web/src/providers/view.ts`). |
| `agy` installed in a terminal stays "Not installed" | The host turns a provider's slot on when a check finds its CLI (`providers/refresh.rs`), but nothing asked for a check after a person installed it outside GOAT: the catalog never refreshed. The Antigravity lookup also searched only PATH and `~/.local/bin`. |

## Change

- Recipes: Antigravity `https://antigravity.google/cli/install.sh` (`agy`), Muse Code `https://dev.meta.ai/install.sh`
  (`muse`), fx `https://fx.sh/setup.sh` (`fx`): the scripts each vendor's install page gives
  (antigravity.google/docs/cli/getting-started, dev.meta.ai/docs/muse-code, fx.sh/docs/getting-started/installation;
  GOAT 1 `docs/user/providers-fx.md` gives the same fx command). Each writes its CLI to `~/.local/bin` (read in the
  scripts, never run). They run like the other vendor scripts: downloaded whole over HTTPS, then run by bash as this user,
  process group ended on cancel or deadline.
- Lookup: `goat2_engine_acp::probe::support::USER_BIN_DIRS` (`~/.local/bin`, `~/.npm-global/bin`, `~/.volta/bin`,
  `~/.local/share/pnpm`, `~/.bun/bin`) feeds the post-install search and the Antigravity lookup; the Antigravity lookup
  also tries Homebrew's `/opt/homebrew/bin` and `/usr/local/bin`.
- Catalog: `apps/web/src/providers/catalogRecheck.ts`: while a built-in CLI is missing, the catalog checks again when it
  opens and when the window comes back (focus, visibility), one check at a time and automatic ones at most every 15 s;
  each missing row has Check (manual, not held back by the gap; its failure is shown).
- After an install the host already probes again (`providers/auth.rs` `watch_install`), covered by
  `crates/goat2-host/tests/remote_provider_flows.rs` (installed false, then true).

Decisions: Windows keeps no recipe. The recipes are POSIX scripts and an installer that is cancelled or times out is
ended with its process group, which only the Unix path has here; installing an npm package on Windows would need a job object to
end npm's children, and it is not testable on this machine. Mobile has no add or install surface; it follows
`setup.canInstall` as sent.

## Proof

Red before the change (same tests, base code):

- `cargo test -p goat2-host-engines --lib providers::install_recipes`: 3 failed
  (`every_recipe_runs_as_this_user_with_an_official_source` "antigravity",
  `antigravity_muse_and_fx_use_their_vendors_installers`, `the_installed_binary_is_found_in_node_manager_folders`).
- `cargo test -p goat2-engine-acp --lib agy_outside`: failed, "Antigravity CLI (agy) is not installed".
- `vitest run src/providers/Catalog.recheck.test.tsx` (with a stub exporting only the names): 2 failed, no
  `server.refreshProviders` on open and no Check.

Green after: see the PR for the exact head and gate output.

## Review (codex gpt-6.1-terra, high, on a2b31b90cc4): approve, 0 P0 / 0 P1, two P2 fixed here

1. Google's installer exits 0 without a change when `~/.local/bin/agy` exists (the CLI updates itself), so Update or
   reinstall of an installed Antigravity would report success for nothing. `Recipe::self_updating` (Antigravity only;
   Muse Code's installer refreshes its launcher and fx's replaces fx) and `install_recipes::reinstall_refusal`, checked
   in `Providers::install_start` (Update goes through it): refused with why. Red:
   `a_self_updating_cli_is_never_reinstalled_over_itself` failed ("refused while installed") against a stub.
2. The catalog's check state, single flight and gap were global, so one machine's check held back or showed on
   another's. Now per provider port (`catalogRecheck.ts` `Rechecks`). Red: `keeps each machine's checks apart` failed
   (machine B never checked while A's check ran).

Noted, not changed: the identity check accepts any executable named `agy`, `muse` or `fx` (as for every driver but
Cursor and Grok); GOAT 1 also refused withdrawn managed Antigravity versions, a gap already recorded in
`probe_antigravity.rs`.

NOT RUN: a real vendor install of agy, muse or fx through the app (network installers; the scripts were read, not run);
Windows; iOS simulator (device access off on this machine).
