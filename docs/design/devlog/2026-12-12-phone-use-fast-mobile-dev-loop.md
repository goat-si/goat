# 2026-12-12 phone-use fast mobile dev loop (anti rebuild loop)

Branch `feat/phone-use-fast-mobile-dev-loop` from `origin/goat2` @ `fb8783cac0`. Class: C2 (agent-facing guide text in
two crates plus a repo skill; no wire, schema or runtime change). PABCD lane: P/B/D by the lead, A and C by an
independent reviewer.

## Problem

An agent iterating on a mobile app UI through Phone Use has no guidance on how to reload an edit, so it reaches for
the commands it knows: `expo prebuild --clean && expo run:ios`, clean `xcodebuild`, `gradlew clean assembleRelease`.
Each takes minutes, and a failed build is often retried unchanged. This repo's own `apps/mobile` `ios:dev` and
`android:dev` scripts run `expo prebuild --clean`, so even GOAT's own mobile work hits the same trap.

## Plan (P)

1. `crates/goat2-host-skills/src/skills/phone_use.rs` (`PHONE_USE_SKILL_MD`, loaded on demand): add a section
   "Fast mobile dev loop (avoid rebuild loops)": name the changed layer first; RN/Expo dev client once per native
   fingerprint + Metro Fast Refresh; native iOS incremental `xcodebuild` with a persistent `-derivedDataPath`;
   native Android incremental Gradle and headless JVM snapshots; Flutter hot reload; keep the device open and verify
   with `screen.phone()`; a rebuild circuit breaker. Pointer to `references/phone.md` section 5.
   `PHONE_USE_SKILL_CORE` (resident, in `builtin.rs`, counted by the prompt-budget ratchet) stays byte-identical.
2. `crates/goat2-host-skills/src/skills/references/phone.md`: new section 5 with an edit-to-reload table,
   per-platform command recipes, and the circuit breaker (one build per unchanged native layer, read the log before a
   retry, stop after the same failure twice, clean/Release only for a named cache fault or one final pass).
3. `os_and_parity_tests.rs`: extend `phone_use_skill_is_registered_loadable_and_covers_safety_and_recipes` so the
   loop guidance (Fast Refresh, hot reload, persistent `-derivedDataPath`, `--build-cache`, headless snapshots,
   the circuit breaker) must stay in SKILL.md and phone.md. Existing no-`$` asserts cover the new prose.
4. `crates/goat2-host-mcp-catalog/src/catalog/device.json`: one sentence in the `device.open` guide (install a
   Debug/dev build once, keep the device open, reload through Fast Refresh / hot reload / incremental builds, rebuild
   only after native or dependency changes; phone-use skill section 5). device.* entries carry no `listing`, so the
   guide is served by `goat_describe` and is outside the prompt-budget ratchet; `mcp-catalog-codegen --check` covers
   allowlists and groups only and must stay clean.
   Decision: no change to the `device.open` result. Adding a hint field changes a tool output contract (C4) and would
   repeat on every open; the guide reaches the agent at the moment it reads device.open. The TS
   `packages/contracts/src/agentSurface/entries/device.ts` mirror already differs from device.json (no Hands-Free
   text) and is left alone.
5. `.agents/skills/test-goat-mobile/SKILL.md`: a 4-tier iteration ladder before the evidence run. Tier 1 `.tsx`:
   Dev build once (only rebuild when `apps/mobile/modules/**`, `plugins/**`, `app.config.*` or native deps
   change, since `ios:dev`/`android:dev` run `prebuild --clean`), Metro `dev:client` + Fast Refresh, the dev-only
   UI components screen (`--route dev/components`, Debug only), `--keep-device`. Tier 2 Android Roborazzi when
   native views are added (no setup in the repo today). Tier 3 iOS incremental `-derivedDataPath
   ~/.cache/goat2/derived/<lane>`, swift-snapshot-testing / HotReloadKit when added (none today). Tier 4 once per
   pushed head: Release-configuration Hermes build of the Dev variant + the paired E2E evidence procedure.

## Verification floor

`cargo fmt --all --check`; `cargo test -p goat2-host-skills`; `cargo test -p goat2-host-mcp-catalog`;
`cargo test -p goat2-host-mcp device`; `cargo clippy -p goat2-host-skills -p goat2-host-mcp-catalog --all-targets
--no-deps -- -D warnings`; `pnpm check:ratchets` (prompt-budget unchanged); `node scripts/check-discipline.ts
origin/goat2 HEAD`.

## Audit (A)

Two independent audits, both FAIL on the first plan, all P1s fixed in the build:

- Grok 4.7 (task `thr_a283a9c8b9e6210d9a91cb4bf67753c0`): P1 Tier 4 must stay `APP_VARIANT=development` with the
  simulator ad hoc signing of `SIMULATOR_SIGNING_SETTINGS` (`scripts/mobile-testflight.ts`, #4772); never
  `mobile-testflight.ts --simulator` (production/preview only, release Pen channel). P1 Flutter `r` written to a pipe
  never reaches the key reader: use the `--machine` daemon `app.restart` with `fullRestart: false`. Confirmed: device.*
  has no `listing` (outside prompt-budget), the core is unchanged, codegen `--check` ignores guide text, the no-`$`
  test covers SKILL.md and phone.md, and the device.open result shape stays as is.
- Opus 5.5 advisor (`aside exec`): same Tier 4 P1, with the exact `GOAT2Dev` Release `xcodebuild` line. P2s taken:
  split prebuild triggers from incremental native builds and add the `pen/**` GoatPen rebind with `PEN_CHANNEL=dev`;
  Android builds run on lidge only and `scripts/android-build.sh` cleans every run; Robolectric already runs in
  several modules (start with `testDebugUnitTest`); `test-without-building` reruns the last binary, so
  `build-for-testing` first; Flutter `--pid-file` with SIGUSR1/SIGUSR2; launch with `phone.openApp` (Phone Use first);
  Tier 1-3 captures are never evidence and `--keep-device` is only for iterating.
- Not taken (P2, follow-up): the resident core pointer says "read when needed or on error"; a build loop is not a
  phone error, so a trigger phrase in `PHONE_USE_SKILL_CORE` would surface section 5 sooner, at a prompt-budget cost.
  This PR keeps the core byte-identical as the brief requires.

## Check (C)

Grok 4.7 post-build review (task `thr_6f75775fae4795f7b51af37ca2a28e56`) of `2d1d7a9bd4`: PASS-WITH-NITS, no P0/P1.
Both A-gate P1s fixed. Fixed forward before the PR: P2 `npx expo-updates fingerprint:generate` needs `--platform ios`
or `--platform android` (it rejects a missing value and `ios|android`); P3 Tier 4 names the `simctl install` path and
the prebuild line names `--clean` for an `ios/` prebuilt for another variant.

## Done (D)

Verification on the PR head (see the PR for the SHA): `cargo fmt --all --check` ok; `cargo test -p goat2-host-skills`
58 passed; `cargo test -p goat2-host-mcp-catalog` 14 passed; `cargo test -p goat2-host-mcp device` 1 passed and
`registry` 19 passed; `cargo clippy -p goat2-host-skills -p goat2-host-mcp-catalog --all-targets --no-deps -- -D
warnings` clean; `pnpm check:ratchets` exit 0 (prompt-budget 15029 / 15129, no input file of it changed;
mcp-catalog-codegen in sync); `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: the Tier 1, 3 and 4 `xcodebuild` lines, Expo, Gradle, Roborazzi and Flutter commands themselves (guide text
only; checked against the repo scripts and the tools' documentation).
