# Mobile memory and Dreaming settings, provider consent revocation (#5921)

## Goal

On a paired phone, Settings > Memory > Configure changes the host's memory and Dreaming choices
(memory in conversations, daily note retention, L1 approval, automatic Dreaming) and grants or revokes
which providers may receive sanitized memory for Dreaming. When the phone cannot change them (older
host, pairing without `settings:write`, offline, still loading) the rows say so and have no tap target
or chevron.

## Baseline & Audit Evidence

Baseline `origin/goat2` 7412d7243c (2026-12-13).

- Reported (issue #5921, Android beta `0.1.0-beta.20261213.3`): the four rows render as value rows with
  a chevron, taps do nothing, no provider consent control exists.
- Inferred from code at 7412d7243c: `apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx`
  builds `MemoryV2Actions` without the four toggle callbacks, so `MemoryV2Screen.tsx` falls back to
  `SettingsRow`, which always passes `onPress` to `ListRow` (chevron).
- Inferred from code at 7412d7243c: `crates/goat2-host-ws/src/ws/phone_policy.rs` classifies any
  `update_settings` carrying a memory field as `LocalUiOnly` on the phone socket, so wiring the mobile
  callbacks alone would have produced switches the host always refuses.
- Inferred: the host already applies a consent change at once
  (`crates/goat2-host-core/src/core/commands/execute_8_9_14.rs` `sync_dream_authorized_providers`), so a
  revoked provider is not used by the next Dreaming run; no host-core change is needed.

## Decisions

- Allow on the phone socket, under `settings:write` and for this machine only, `memoryEnabled`,
  `memoryEpisodicRetention`, `memoryDreamEnabled`, `memoryDreamRequireL1Approval` and
  `memoryDreamAuthorizedProviders`. Keep `memoryDreamModel`, `memorySyncEnabled`,
  `memorySemanticEnabled` and every other setting local. Basis: the issue's PRD-11 expectation and the
  owner rule "Remote machines (owner 2026-12-07)" in AGENTS.md (same trust as starting a thread).
- Advertise `host_memory_settings` in `phone_hello` for paired phones (temporary web sessions advertise
  nothing), so a phone shows read-only rows with "Update GOAT on {device}…" on an older host instead of
  a switch that fails.
- Consent model: the host's explicit list `memoryDreamAuthorizedProviders` (absent = empty = no
  provider). The base has no separate opt-out field, so there is nothing else to support. Rows show
  ready, signed-in providers plus every saved grant (a removed provider's grant stays revocable), the
  same rule as `apps/web/src/settings/memory/MemoryDreamProviderConsent.tsx`.
- One writer per screen: writes go only to the client that is connected now, one at a time; a refused
  save shows the host's message and the switch springs back (`ListToggleRow` rejection path).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_e2e_5921_mobile_memory_settings` | E2E fix lane #5921 | host-ws phone policy, client-runtime memory settings methods, mobile memory route | 2fbc90ef63 implementation, 7bb553c110 + ec1c6004f7 review fixes (2026-12-13) |

## Reviews

Two independent pre-PR reviews of 2fbc90ef63 (`codex` anthropic/claude-opus-5-5 and `antigravity`
gemini-4-neon). Both found the phone policy change exhaustive and safe: every `UpdateSettings` field is
named, `machine: Some(_)` and mixed frames are refused, `settings:write` is required, and a phone could
already start threads on any provider. Shared finding (Opus P2, Gemini P1): the four switches kept a
local override and ignored later host changes. Fixed in 7bb553c110 (switches follow the settings feed;
an override clears when the host value changes). Gemini P2s fixed in ec1c6004f7: feed failure after a
first value, the in-flight guard across reconnects, consent built from the current client's feed,
retention error clearing, and the empty provider prompt while loading. Left as follow-ups (P3): a live
provider list in place of the one-shot snapshot, install/sign-in phases in the readiness rule, the
older read-only value rows elsewhere on Configure, and a neutral message for read-only sessions.

## Verification Proofs

On ec1c6004f7 unless noted (first set on 2fbc90ef63):

- `cargo test -p goat2-host-ws --lib -- phone_update_settings phone_hello`: 7 passed, 0 failed. The two
  new tests fail (0 passed, 2 failed) against the base `phone_policy.rs`/`phone_live_view.rs`.
- `cargo clippy -p goat2-host-ws --lib --tests`: exit 0, no warnings in goat2-host-ws.
- apps/mobile `vp test run --project react src/features/settings/`: 25 files, 309 passed on ec1c6004f7.
  The new `SettingsMemoryRouteScreen.memorySettings.test.tsx` fails 7/7 against the base route and screen;
  the review regression tests fail against the code before each fix (2/2 before 7bb553c110, 2 of 3 before
  ec1c6004f7; the third covers consent kept across a desktop grant, which already held).
- `cargo test -p goat2-host-ws --lib -- phone_update_settings phone_hello ws::phone::`: 42 passed on ec1c6004f7.
- apps/mobile `vp test run --project unit` (React Compiler coverage, startup module graph, i18n catalogs):
  2021 passed.
- packages/client-runtime `vp test run src/goat2/memorySettingsMethods.test.ts src/goat2/memoryMethods.test.ts`: 11 passed.
- `pnpm typecheck`: exit 0. `pnpm lint:oxlint` on the changed paths: exit 0.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
  `node scripts/react-compiler-bailouts.ts --app mobile` on the three changed screen files: 0 bailouts.
- `pnpm check:ratchets`: only `rust-file-lines-over-1000 135 / 134`, present on the base (no touched
  Rust file is over 1000 lines).

NOT RUN: `cargo clippy -p goat2-host-ws -- -D warnings` (stops first in untouched goat2-host-service
`update/volume_guard.rs:172` `unnecessary_cast` on Linux).
NOT RUN: iOS Simulator Release Hermes boot and PR screenshot (Linux machine; needs a Mac before merge).
NOT RUN: Android emulator end-to-end against a live host.

## Open Gaps

1. P1 for merge: Mac captures the Release Hermes simulator screenshot of Configure with the switches and
   Provider access populated (AGENTS.md section 8) and uploads it with `scripts/pr-evidence-upload.sh`.
2. The host must ship this phone policy before phones can write; until then phones show the read-only
   "Update GOAT" state.

