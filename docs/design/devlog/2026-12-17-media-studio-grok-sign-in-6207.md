# Media Studio Grok sign-in (#6207)

## Goal
Media Studio > Providers shows Grok as signed in when GOAT's Grok provider (or the terminal `grok` CLI) is signed in, never starts a Grok agent turn while probing, and tells a missing CLI ("Not installed") from a signed-out one ("Not signed in").

## Baseline & Audit Evidence
- Baseline `origin/goat2` e75a058c83 (2026-12-17).
- Reported (issue #6207): `grok 1.0.112` has no `whoami` subcommand; `grok whoami` ran as a prompt (~7 s), the 2 s probe timed out, and each probe left a session in the CLI's sessions folder.
- Inferred from code at e75a058c83:
  - `crates/goat2-host-media-gen/src/byos/grok_cli.rs` `probe` ran `grok whoami` and looked for "logged in"; probe and generation set no `GROK_HOME`.
  - GOAT's Grok engine pins `GROK_HOME` to the active slot (`crates/goat2-engine-acp/src/agents/grok.rs` `launch`/`finish_launch_for_instance`, `grok_slots.rs` `scrub_and_pin_launch_command`) and probes sign-in with `grok models` (`crates/goat2-engine-acp/src/probe_grok.rs` `probe_grok_models`, recheck after an expired-token "not logged in").
  - Slot choice came from the instance config (`grokLegacySub` etc.) parsed only in `crates/goat2-host-engines/src/engine/acp/builtin.rs` `grok_slot_config`.
  - Every BYOS CLI probe returned a bool, so a missing CLI read "Not signed in".

## Decisions
- Slot config parsing moved to `grok_slots::GrokSlotConfig::from_instance_config` / `persisted_slot_config`; host-engines delegates, media-gen reads the same.
- New `crates/goat2-host-media-gen/src/byos/grok_launch.rs`: the default `grok` instance's active slot is pinned (`GROK_HOME`, namespace, Private Inference vars, legacy binary pin) when it holds a sign-in and passes `ensure_slot_home` with no symlinked `auth.json`; otherwise the CLI's own home (`GROK_HOME` or `~/.grok`) is kept, so a terminal `grok login` still works.
- Probe: `grok models` (engine parser), one recheck on "not logged in" with a sign-in on disk, on-disk sign-in decides when the CLI gives no answer. Generation (image and video) runs with the same launch. Foreign provider keys, MCP auth and host identity vars are removed from every `grok` child, as in `scrub_inherited_env_for_provider`.
- Contract: `MediaProviderStatus.cliAuth` (open enum `MediaCliAuthState`: `not_installed`, `not_signed_in`, `signed_in`) on BYOS rows; clients fall back to `detected` for older hosts (`@goat2/client` `mediaProviderCliAuth`). Web panel, mobile sheet and web i18n (9 locales) read it; mobile reuses its existing "Not installed" string.

## Branches & Commits
- Lane branch `goat/318d1469`, rebased onto `origin/goat2` ef62e52a1f (unrelated sidebar change): 0a88163437, 7971d40e5b, 5597197f15, ad68f69fb1, a0eba4f446 and this entry. Before the rebase the same commits were 4cde91dbea, ae0d49e2ba, 09a35bdc76, 836f37bc7b, ac395a9bd7 on e75a058c83; the review rounds and the checks below ran on those.

## Verification
- Fail first: the regression scenario (Slot A signed in, `grok` installed, fake CLI failing on `whoami`) run against the e75a058c83 sources failed with "Media Studio must never run `grok whoami`"; the web panel test against the old panel failed with `Expected "Not installed · Local subscription", Received "Not signed in · Local subscription"`.
- `cargo test -p goat2-host-media-gen`: 53 passed (10 in `byos::grok_launch`, the service-level three-state test in `byos_tests`).
- `cargo test -p goat2-contracts -p goat2-engine-acp -p goat2-host-engines -p goat2-host-media-gen`: 2295 passed, 0 failed, 1 ignored.
- `cargo clippy -p goat2-contracts -p goat2-engine-acp -p goat2-host-engines -p goat2-host-media-gen -p goat2-host-mcp -p goat2-host-ws --all-targets -- -D warnings`: exit 0. `cargo fmt --all -- --check`: clean.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 7 passed, generated TS and schema updated.
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `node scripts/check-discipline.ts e75a058c83 HEAD`, `git diff --check`: pass. Vitest: `@goat2/client` 2551 passed; web media-studio + media-gen 14 passed; mobile media-gen 40 passed; web browser `MediaStudioProviders.browser.test.tsx` 2 passed (light/dark captures).
- Independent review (Astra 6.3, high, default tier): round 1 P0=0 P1=4, all fixed in 09a35bdc76 and 836f37bc7b; round 2 P0=0 P1=0.
- NOT RUN: real `grok` CLI against a live xAI account; Windows host; iOS simulator Release Hermes capture for the `apps/mobile` change (this lane runs on Linux).

## Open Items
- Review P2s, fixed forward: Windows PATHEXT-aware `which` for BYOS CLIs; honoring the provider's `binaryPath` / `GOAT2_GROK_BIN`; binding the probed launch to execution across the 15 s probe cache; bounding launch resolution inside the probe budget. P3: typed validation in `persisted_slot_config`.
