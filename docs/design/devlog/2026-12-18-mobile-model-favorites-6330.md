# Mobile model favorites saved on the GOAT 2 host (#6330)

## Goal
Tapping a model's star in the phone's model picker (Settings > GOAT Bot > Model, or a thread's model sheet) stars or
unstars it on the paired computer, with no "Favorites not saved" dialog. Issue: goat-si/goat#6330.

## Baseline & Audit Evidence
Baseline `origin/goat2` f33db24edf (2026-12-18). Read from code (inferred), then proven by the fail-first runs below.

- The star calls v1 `server.updateSettings { setModelFavorites }`
  (`apps/mobile/src/features/threads/thread-settings-session.tsx:211-225`) and shows "Favorites not saved" on failure
  (`:231`).
- On a Pen phone socket `server.updateSettings` was in `GOAT2_PHONE_LOCAL_ONLY_RPC_METHODS`
  (`packages/client-runtime/src/goat2/phonePolicy.ts:95`), so `commandPermissions.authorize` refused it with "This
  action is only available on the host desktop app." (`packages/client-runtime/src/state/commandPermissions.ts:84`)
  before anything reached the host.
- The host could not have taken it anyway: `HostSettings` and `update_settings` had no favorites field
  (`crates/goat2-contracts/src/settings.rs`, `crates/goat2-contracts/src/subscribe/client_frame_settings_projects.rs`),
  the Pen session served no `server.updateSettings` handler (`packages/client-runtime/src/goat2/session.ts`
  `goat2Methods`), and its v1 settings projection left `favorites` null.
- Desktop web keeps its stars per device in localStorage (`apps/web/src/providers/favorites.ts`); unchanged here.

## Decisions
- Owner directive: persist favorites over the host settings path. The host keeps `HostSettings.modelFavorites`
  (in `settings.json`), changed only by `update_settings.setModelFavorites` with v1's star/unstar semantics
  (`packages/shared/src/serverSettings.ts:416-431`), so concurrent taps from two devices do not overwrite each other.
- Phone policy: `setModelFavorites` alone, on this machine, is a phone setting under `settings:write`, like
  prompt suggestions. Mixed with any other field, or naming another machine, it stays `LocalUiOnly`.
- Bounds: 256 favorites and 256 changes per frame. Provider ids follow v1's slug rule, model ids are trimmed,
  non-empty, at most 256 characters, no control characters. A star past the cap is refused before anything is saved.
  A hand-edited `settings.json` keeps its valid entries.
- A host that keeps stars announces the phone capability `model_favorites` (like `host_memory_settings`), and the
  settings feed leaves an empty `modelFavorites` out. The first push wrote `"modelFavorites":[]` on every settings
  frame, which put the `mcp-catalog-boot` wire budget 11 bytes over its ceiling (5083 > 5072 decoded bytes) in CI.
  The capability keeps the frame at its old size without raising the budget. On a host without it the phone says
  "Update GOAT on this computer to save favorite models from your phone." instead of sending a frame the older host
  would refuse.
- v1's `migrateModelPreferences.favorites` is dropped on GOAT 2 hosts: the host's list is the record.
- The settings catalog lists `modelFavorites` as person-only (every `HostSettings` field must be listed). A person's
  settings patch may not replace the whole list (`model_favorites_requires_star`); stars change one at a time.
- `crates/goat2-host-core` stays under its line ratchet: seven one-to-one `if let Some` assignments in the
  `update_settings` handler moved into the existing `assign_opt!` list, with no change in behavior.

## Wiring
| Layer | Piece | Path |
|---|---|---|
| Contract | `ModelFavorite`, `ModelFavoriteChange`, caps | `crates/goat2-contracts/src/settings.rs` |
| Contract | `HostSettings.model_favorites` (feed and file) | `crates/goat2-contracts/src/settings.rs` |
| Contract | `model_favorites::{clean_changes, apply, keep_valid}` | `crates/goat2-contracts/src/settings.rs` |
| Contract | `update_settings.setModelFavorites` | `crates/goat2-contracts/src/subscribe/client_frame_settings_projects.rs` |
| Contract | generated TS and JSON Schema | `packages/contracts-rs/src/generated/`, `packages/contracts-rs/schema/` |
| Host | apply, cap refusal before save | `crates/goat2-host-core/src/core/commands/execute_8_9_14.rs` |
| Host | phone policy (`settings:write`, alone, this machine) and `model_favorites` hello capability | `crates/goat2-host-ws/src/ws/phone_policy.rs`, `phone_live_view.rs` |
| Host | settings catalog: person-only, read-only as a whole list | `crates/goat2-host-ports/src/control/settings.rs`, `crates/goat2-host-ports/src/mcp/control_extended.rs` |
| Runtime | favorites-only patch is not local-only | `packages/client-runtime/src/goat2/phonePolicy.ts` |
| Runtime | permission gate the dialog came from | `packages/client-runtime/src/state/commandPermissions.ts` (unchanged) |
| Runtime | `server.updateSettings` -> `update_settings` | `packages/client-runtime/src/goat2/notificationsMethods.ts` |
| Runtime | handler registration, `modelFavorites` -> v1 `favorites` | `packages/client-runtime/src/goat2/session.ts` |
| Mobile | star toggle and failure dialog | `apps/mobile/src/features/threads/thread-settings-session.tsx` (unchanged) |
| Mobile | star state from `settings.favorites` | `apps/mobile/src/features/threads/thread-settings-session.tsx` (unchanged) |

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/6330-mobile-model-favorites` | #6330 lane | contract, host, runtime | see PR (2026-12-18) |

## Verification Proofs
Fail-first (production change reverted, tests kept), 2026-12-18:
- `vp test run src/goat2/notificationsMethods.modelFavorites.test.ts src/goat2/mobileRpcMethods.test.ts` -> 5 failed (policy refused
  the star, no handler, `favorites` stayed null).
- `vp test run src/state/session.test.ts` -> 1 failed (`permissionAtom` false for a star on a Pen socket).

Host fail-first (production change reverted, tests kept), 2026-12-18:
- `cargo test -p goat2-host-ws --lib model_favorites` with `setModelFavorites` removed from the phone fields -> 1 failed
  (policy `LocalUiOnly` where `settings:write` was expected).
- `cargo test -p goat2-host --test model_favorites_ws` with the apply line removed -> 1 failed (no saved list was
  broadcast; the test timed out waiting for the settings frame).

After the fix, 2026-12-18 (observed now):
- `cargo test -p goat2-contracts` -> all binaries ok (3 new `settings::tests::*model_favorite*` tests; roundtrip and
  generated fixtures updated with `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`).
- `cargo test -p goat2-host-ws -p goat2-host-ports --lib` -> 515 and 394 passed.
- `cargo test -p goat2-host-mcp-dispatch --lib` -> 616 passed, 1 failed:
  `mcp::thread_groups::tests::force_stop_answers_when_the_engine_never_stops` failed under load and passed alone
  (`--lib force_stop_answers_when_the_engine_never_stops` -> 1 passed). It does not touch settings.
- `cargo test -p goat2-host-cli -p goat2-host-control-runtime` -> 123 and 13 passed.
- `cargo test -p goat2-host` with `--test model_favorites_ws`, `provider_order_ws`, `mcp_control_extended`, `control_cli`,
  `remote_settings`, `remote_settings_mcp`, `snooze_settings`, `forge_wiring`, `thread_title`, `session_instructions`,
  `inbox_frames`, `code_mode` and `worktree_restore` -> all passed.
- `cd packages/client-runtime && pnpm exec vp test run` -> 419 files, 5081 tests passed.
- `apps/mobile` `vp test run src/features/threads/thread-settings-session.test.tsx` -> 12 passed.
- `pnpm -r typecheck` (includes `@goat/mobile`) -> exit 0. `pnpm lint:oxlint` -> exit 0. `pnpm check:ratchets` -> exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings. `git diff --check` -> clean. `cargo fmt --all -- --check` -> clean.
- Review: Codex `gpt-6.3-astra`, high effort, default tier, 1 round -> P0: 0, P1: 0. Its notes were fixed: the
  settings answer is now read back from the host after the save, and the host test accepts the answer and the broadcast in either
  order. Kept: a frame may still carry stars together with another phone setting (for example prompt suggestions). Both
  need `settings:write` on this machine, and a refused star saves nothing.

Wire budget fix, 2026-12-18 (observed now, after the capability change):
- `cargo test -p goat2-host-ws --test wire_budget` -> 6 passed. Row #5 `mcp-catalog-boot` decodes 5063 B against the unchanged
  5072 B ceiling (CI on the first push measured 5083 B).
- `cargo test -p goat2-contracts` -> all passed (fixtures and generated files blessed again).
  `cargo test -p goat2-host-ws --lib phone` -> 81 passed.
- `cargo test -p goat2-host` with `--test phone_ws`, `model_favorites_ws`, `mcp_control_extended`, `provider_order_ws` and
  `remote_settings` -> all passed.
- client-runtime `vp test run` -> 420 files, 5085 tests passed. Mobile `thread-settings-session.test.tsx` -> 12 passed.
- `pnpm -r typecheck`, `pnpm lint:oxlint` and `cargo fmt --all -- --check` -> exit 0.
- Follow-up: `@goat2/client` listed `modelFavorites: []` among the serialized defaults, so `settings.test.ts` failed in CI
  (Fast TypeScript checks). It now sits in `HOST_SETTINGS_ABSENT_BY_DEFAULT` (`packages/goat2-client/src/settings.ts`).
  Then every step of the Fast TypeScript job ran locally: `pnpm --filter @goat2/client test` (2605 passed),
  `@goat2/motion`, the web and mobile core parity tests, `pnpm -r typecheck`, the Electron fuses check,
  `@goat2/oxlint-plugin` and `pnpm lint:oxlint`, and `pnpm check:ratchets`. All exited 0.

NOT RUN: `cargo test -p goat2-host --test part2_mcp_events_policy_sandbox` passed 3 of 4. `h28_dynamic_workflow_real_os_sandbox_toctou_and_1mib_cap` needs the `goat2-sandbox-exec` binary built first, and that binary has nothing to do with settings.
NOT RUN: iOS Simulator or Android paired end-to-end with the star tap (the coordinator runs it for runtime changes).
NOT RUN: the full `cargo test --workspace`.

## Open Gaps
- Desktop web still keeps stars per device (localStorage), so stars made on the phone do not show on the desktop
  picker and the other way round. Next step: read and write `HostSettings.modelFavorites` in `apps/web` and migrate the
  localStorage list once.
- Hiding a model from the phone (`setModelsHidden`) is still desktop-only on GOAT 2 hosts.
