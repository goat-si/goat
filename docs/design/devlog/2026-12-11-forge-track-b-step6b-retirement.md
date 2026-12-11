# Forge Track B Step 6B: retire the Node forge helper and the ten source-control packages

## Goal

Delete `apps/forge-helper`, its Rust supervisor (`HelperBackend`) and the ten `packages/v1/source-control-*` packages
after Step 6A made native Rust the default for all seven forge providers, following the Step 6A retirement audit
([2026-12-11-forge-helper-retirement.md](./2026-12-11-forge-helper-retirement.md)) row by row, while keeping every
forge provider, `forge.providers`, credential isolation, the dispatch fence, quota and spend reporting, watch behavior,
the recorded replay contracts, and updater compatibility for hosts from before this step.

## Baseline

- Base: `origin/goat2` `df1717c909` (2026-12-11): #5178 (Step 6A, `82fda87602`) and #5166 (Node Exit NE-3, the
  browser helper deletion with `LEGACY_BROWSER_HELPER_ENTRIES`). Provenance in code and docs that cites the deleted
  trees resolves at `82fda87602`, the last commit that has them.
- Branch `goat2_forge-step6b-retire-helper`.

## Decisions

- **Native-only routing.** `RouterForgeBackend` (`crates/goat2-host-forge/src/forge/native/router.rs`) holds only
  native backends: no helper, no fallback backend, no `Route::Helper`. A provider outside the selection, without a
  backend, or unknown is `Route::Refused` (`Unavailable`). The GitLab CLI login and the Forgejo/Gitea token check come
  only from the native GitLab and Forgejo backends; quota reports only from native backends.
- **GOAT2_FORGE_NATIVE after 6B** (audit decision 2). Unset, blank, `all`, `1`, `on`, `true` and a list naming all
  seven providers select every provider. `0`, `off`, `false`, `helper`, `none` and any partial list asked for the
  removed helper: `NativeConfigError::HelperRemoved` ("asks for the Node forge helper, which was removed; unset it"),
  logged as an error at host start, and every forge call is refused until the variable is unset. The other parse errors
  (unknown slug, duplicate, empty item, mixed keyword, too long, not Unicode) are unchanged.
- **Shared primitives moved before deletion** (audit table rows for `helper.rs` and its consumers): `forge/quota.rs`
  (`QuotaReport`, `QuotaSeen`, `QuotaBucket`, `Refusal`), `forge/spend.rs` (the `quota.spend` parser, moved by
  `git mv`), `forge/pr_read_decode.rs` (`decode_pr_read`), `protocol::validate_summary` and
  `child_env::ALLOWED_ENV_VARS`. The helper-only `GitLabCliCredentialSource` and the `HelperBackend` Gitea reader went
  with it; the native GitLab and Forgejo backends already provide both.
- **Host construction.** `ForgeHostConfig` loses its `helper` field; `default_helper_config`,
  `helper_config_with_credential_context`, `helper_config_from_vars` and `FORGE_HELPER_HEAP_MB` are gone. A production
  host (`ForgeHost::open` without a config) always builds the native router with the data folder as credential context;
  a test config serves forge only from its injected service and reads nothing from the environment.
- **Updater compatibility** (audit "Updater compatibility"). Hosts from before 6B check a new server archive with their
  own updater (`crates/goat2-host-service/src/update/server_archive.rs` `SERVER_HELPERS` and the installers'
  `linux_server_pieces` / `darwin_server_pieces` at `df1717c909`), which require `forge-helper/package.json`,
  `forge-helper/dist/main.js` and `forge-helper/node_modules/`. Mirroring #5166 exactly:
  `scripts/release/server-archive-layout.ts` `LEGACY_FORGE_HELPER_ENTRIES` joins `legacyUpdateCompatEntries` for every
  target, `scripts/release/package-platform-release.ts` `writeLegacyForgeHelperStandIns` writes inert stand-ins
  (package name `@goat2/forge-helper-retired`, a `node_modules/.retired` marker so zip tools keep the folder, a
  `dist/main.js` that prints a retired message and exits 1) in platform and mac packaging, and the release verifier
  keeps requiring them. New hosts and installers no longer require any forge entry. Remove the stand-ins only after a
  supported-upgrade-window decision.
- **Environment scrubbing kept** (audit row `goat2-engine-api`): `GOAT2_FORGE_HELPER_ENTRY`/`_NODE`/`_RUN_AS_NODE` stay
  in `HOST_RUNTIME_ENV_KEYS`, the engine scrub tests, the parity runner's scrub list and the desktop launcher tests for
  at least one release, because an older parent may still inject them. Nothing reads them any more.
- **Recorded contract corpus kept** (audit row `tests/fixtures/forge-contract/**`): every recorded JSON stays and the
  replay harness keeps comparing native answers to it. Generators that imported deleted TypeScript were retired; the
  `pr_watch` normalization fixture moved to `crates/goat2-host-core/src/core/pr_watch/fixtures/`.
- **Tests removed with the helper.** `crates/goat2-host/tests/forge_helper.rs` and `helper/{tests,credential_writer_tests,spend_wire_tests}.rs`
  tested the Node supervisor (process tree, initialization, child environment allowlist, restart pauses, wire
  framing); service-level behavior they also touched (account isolation, coalescing, rotation and invalidation fences)
  stays covered by `crates/goat2-host-forge/src/forge/tests.rs` and `pr_writes_tests.rs`. The ignored differential test
  `cascade_matches_the_helper_cascade` lost its comparison source; the native cascade keeps its real-repository,
  conflict, squash-merge and invalidation tests. The ignored live watch proof
  (`extra_dispatch/tests.rs` `pull_request_watch_live_public_cycle`) now runs on a native router.
- **Web e2e.** `apps/web/e2e/pr-wp1.spec.ts` (+ `pr-wp1-helper.cjs`) only exercised the helper wire (scope ids, error
  mapping, helper restart, leak canary) through `GOAT2_FORGE_HELPER_*`, which a host has ignored since 6A made native
  the default; it is deleted. `pr-mentions-reverted.spec.ts` keeps its real-host checkpoint revert part (Verdict #90)
  and drops the PR mention part fed by the fake helper; the composer's PR mention menu, categorized errors, Retry and
  `aria-activedescendant` stay covered by `apps/web/src/v1/seam/goat2/composer/composerPrAcceptance.test.tsx`. A
  native GitHub backend cannot be pointed at a loopback fake in a production host, and adding such a hook is out of
  scope.
- **forge.providers (6A review P2).** Fixed forward in this PR: see "Work".
- **Delegation.** gpt-6.1-terra (high) workers did the TypeScript, packaging, CI, ratchet, lift and docs half in two
  rounds and the `forge.providers` slice; the lead did the Rust removal, reviewed and merged every worker commit, and
  finished the two helper-dependent web specs and the reference audit.

## Reference audit (on the final head)

`rg -n --hidden -g '!.git' -g '!node_modules' -g '!target' 'forge-helper|forge helper|GOAT2_FORGE_HELPER_|HelperBackend|@goat/source-control-|packages/v1/source-control-' .`
leaves only these kinds of matches:

- legacy updater stand-ins: `scripts/release/{server-archive-layout,package-platform-release,package-mac-release}.ts`
  and their tests, `scripts/release/verify-release-artifacts.test.ts`, `crates/goat2-host-service/src/update/tests.rs`;
- stale-file cleanup fixtures: `scripts/release/{windows-nsis-update.test,windows-update-e2e}.ts`;
- kept environment scrubs: `crates/goat2-engine-*`, `crates/goat2-parity/src/goat2_runner.rs`,
  `scripts/test-self-hosting-guards.sh`, `apps/desktop/src/{hostSupervisor,shell/externalLauncher}.test.ts`,
  `crates/goat2-host/tests/forge_native_default.rs` (proves those variables start nothing);
- provenance pinned at `82fda87602`: native forge source comments (pinned once in `native.rs`), `docs/PROVENANCE.md`,
  `packages/goat2-client/src/pullRequestWire.ts`, design pages with a "Retired" note;
- dated history: `docs/design/devlog/**`, `docs/lanes/**`, resolved `docs/backlog` entries.

## Work

- `054f2425c6` Rust: remove the helper supervisor and `helper_*` modules, move the shared primitives, native-only
  router and selection, host construction, updater `SERVER_HELPERS`, tests (lead).
- `9c04ffbbed`, `ac8f7e56a9`, `b1edabe089`, `9e6110bd57` release and desktop packaging with the legacy forge stand-ins,
  deletion of `apps/forge-helper` and the ten packages, lift maps and lockfile, retired corpus generators, pinned
  provenance, Windows smoke policy (worker round 1).
- `837301241c`, `f18b969326`, `03c4b208e6`, `6a4d1f8a05` orphaned `@goat2/client` exports removed (their only consumers
  were the deleted packages), parity and live-check docs, provider-skills proof without the helper, backlog ownership
  (worker round 2).
- `5fffd5cf9b` helper-only web e2e retired, retired-helper notes on design pages, stale comments (lead).
- `d43d6b9859` `forge.providers` (6A review round 1 P2, "fix forward before 6B"): GitHub, GitLab and the `v1_bridge`
  providers (Forgejo, GitCafe, Cursor Origin) answer the full seven-entry registry through `v1_wire/statuses.rs`
  `list_with` with their own entry in its slot, as the retired helper's registry did (`apps/forge-helper/src/drivers/registry.ts:330-347`
  @ `82fda87602`). Probes are injected (`SystemProber` in production, scripted in tests); recorded fixtures are unchanged
  and their replays compare the provider's own entry. RED first: `providers_include_available_gitcafe` failed (GitCafe
  `missing`) before the change (worker slice).

## Review

- Independent final review, gpt-6.1-terra (high), one round, on `f6906beabf`: **P0/P1: none.** The reviewer checked
  by inspection that the staged legacy entries match the updater and installer requirements of a `df1717c909` host on
  Linux, Windows and macOS, that every invalid configuration refuses, and that every native dispatch is fenced.
- P2 (fixed here): `v1_wire/statuses.rs` looked up the literal `glab` on `PATH`, so on Windows (`glab.exe`) every
  provider list but GitLab's own reported GitLab missing. `resolve_in` now also tries `<command>.exe` on Windows, like
  `gitlab/cli_auth.rs` `Glab::resolve`; test `resolve_finds_the_windows_exe_and_the_plain_name` (new function).
- P2 (fixed here): the GitLab entry of every other provider's list repeated the helper's "credentialed reads are
  unavailable until redirect safety is verified" detail, which the helper cleared after a `glab` redirect proof and
  which native HTTP reads never needed; it is now `null`, like the native GitLab backend's own entry. RED first:
  `the_gitlab_entry_carries_no_redirect_safety_detail` failed with the old detail string. Replays of the helper's
  recorded lists normalize only that field (`statuses::native_view`, `contract_tests.rs` `divergence`); the fixture
  files are unchanged.
- Also fixed: `goat2-engine-api` `helpers_and_node_beside_the_host_are_found_only_when_present` now creates
  `engine-helper` and checks a different absent name (the first edit made both names the same).

## Verification

Observed on Linux (lane machine, 785 GB free), code head `505dee65ed` (the docs-only devlog commit above it changes no
code; the PR body repeats every gate on the exact PR head):

- `scripts/disk-preflight.sh` 0; `git diff --check df1717c909 HEAD` 0; `cargo fmt --all --check` 0.
- `cargo clippy -p goat2-host-forge -p goat2-host-core -p goat2-host -p goat2-host-service --all-targets -- -D warnings` 0.
- `cargo check --workspace --locked` 0.
- `cargo test -p goat2-host-forge`: 851 passed, 0 failed, 1 ignored (pre-existing measurement). `cargo test -p goat2-host-service`:
  626 passed, 0 failed, 1 ignored (includes `update_accepts_old_and_new_archives_across_helper_retirements` and
  `update_needs_no_forge_helper_and_accepts_its_legacy_stand_ins`). `cargo test -p goat2-engine-api`: 88 passed.
- `cargo test -p goat2-host --test forge_native_default --test forge_wiring --test pr_card_state`: 0 failed (real host:
  forge served natively, nothing started from `GOAT2_FORGE_HELPER_*`, with `GOAT2_FORGE_NATIVE` unset and `=0`).
- `cargo test -p goat2-host-core --lib -- pr_watch diagnostics extra_dispatch`: 113 passed, 0 failed, 1 ignored (the
  live GitHub watch proof).
- `pnpm install --frozen-lockfile` 0; `pnpm -r typecheck` 0; `pnpm check:ratchets` 0; `pnpm check:parity` 0;
  `pnpm check:i18n` 0; `python3 scripts/check-layers.py --manifests` 0;
  `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- `python3 scripts/v1-lift.py --check` 0; `bash scripts/test-v1-lift.sh` 0; `bash scripts/test-install-goat2-server.sh` 0;
  `bash scripts/test-self-hosting-guards.sh` 0.
- `node --experimental-strip-types --test scripts/verify-electron-fuses.test.ts scripts/release/*.test.ts`: 218 tests,
  210 passed, 0 failed, 8 skipped (platform-only cases).
- `pnpm --filter @goat2/client test`: 1867 passed. `apps/web` `src/lib/ratchets.test.ts`: 9 passed.
- `pnpm --filter @goat2/desktop test`: 1461 passed, 5 failed, 5 skipped. The 5 failures are all in
  `apps/desktop/src/updates/applyVerifiedUpdate.test.ts` ("swap helper script (real /bin/sh)"), a file this branch does
  not touch; the same file at `df1717c909` fails the same 5 of 42 on this machine (pre-existing, environment).

NOT RUN: a real upgrade of an installed pre-6B host (macOS, Linux, Windows) to an archive built from this branch, real
release packaging and archive inspection (Windows zip included), NSIS upgrade, the web Playwright suites (including the
trimmed `pr-mentions-reverted.spec.ts`), live provider calls, the full `goat2-host-core` and `goat2-host` suites beyond the
targets above, macOS and Windows builds, three-OS `ci:full` (dispatch on the integration tip after landing, per policy).
